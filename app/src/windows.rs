use std::ptr::NonNull;

use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType};
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, FreeConsole, GetStdHandle, STD_OUTPUT_HANDLE,
};

/// RAII guard for the attached parent console.
/// Frees the console on drop if it was successfully attached.
pub(super) struct Console {
    attached: bool,
}

impl Console {
    // When linked with the windows subsystem windows won't automatically attach
    // to the console of the parent process, so we do it explicitly. This fails
    // silently if the parent has no console.
    //
    // However, if stdout/stderr are already redirected (e.g., `ruffle.exe > file.txt`),
    // we should NOT attach to the console as that would bypass the redirection.
    // See: https://github.com/ruffle-rs/ruffle/issues/9145
    pub(super) fn attach() -> Self {
        // Check if stdout is already redirected to a file or pipe
        // SAFETY: STD_OUTPUT_HANDLE is a valid standard device constant.
        let stdout_handle = NonNull::new(unsafe { GetStdHandle(STD_OUTPUT_HANDLE) });

        let should_attach = stdout_handle.is_none_or(|mut handle| {
            // SAFETY: GetFileType accepts any handle value including INVALID_HANDLE_VALUE,
            // returning FILE_TYPE_UNKNOWN in that case.
            let file_type = unsafe { GetFileType(handle.as_mut()) };

            // If output is redirected to a file or pipe, don't attach to console
            // as that would bypass the redirection
            !matches!(file_type, FILE_TYPE_DISK | FILE_TYPE_PIPE)
        });

        let attached = if should_attach {
            // Otherwise, attach to parent console for interactive use
            // SAFETY: ATTACH_PARENT_PROCESS is a valid constant for AttachConsole.
            // This call fails silently if the parent has no console.
            (unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }) != 0
        } else {
            false
        };

        Self { attached }
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        if self.attached {
            // Without explicitly detaching, cmd won't redraw its prompt.
            // SAFETY: We only call FreeConsole if it was previously successfully attached.
            unsafe { FreeConsole() };
        }
    }
}

/// AQW build (Mugetsu): runs at high priority and opts out of Windows 11's "EcoQoS" power
/// throttling, which otherwise lowers the clock speed of a process Windows considers in the
/// background (e.g. while another window has focus) and caused frame drops. The old .NET
/// launcher did this from outside; doing it here keeps the launcher trivial.
pub(super) fn aqw_tune_process() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, HIGH_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
        ProcessPowerThrottling, SetPriorityClass, SetProcessInformation,
    };
    // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing; the struct
    // pointer and size describe a valid PROCESS_POWER_THROTTLING_STATE. Failures are ignored.
    unsafe {
        let process = GetCurrentProcess();
        SetPriorityClass(process, HIGH_PRIORITY_CLASS);
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        SetProcessInformation(
            process,
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

/// AQW build (Mugetsu): a crash in native code (almost always a graphics driver, e.g. Intel's
/// Vulkan driver igvk64.dll) used to make Mugetsu vanish without a word: Rust's panic hook only
/// sees Rust panics. This catches it, writes where it happened to the log and says what
/// happened instead. If the Vulkan driver crashed while Mugetsu was starting, it remembers that
/// (see `mugetsu::save_vulkan_crash`) and offers to start Mugetsu again, which then uses
/// DirectX 12; the same for DirectX 12, which is then replaced by Vulkan (Mugetsu 2.0.0,
/// `mugetsu::save_dx12_crash`).
/// Turu: this process is a process tab's client (`client.rs`): its crashes show no message box.
static CLIENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turu: marks this process as a process tab's client, for `crash_filter`.
pub(super) fn set_client() {
    CLIENT.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Mugetsu 2.0.0: set while a native crash is being handled, and once its report is written.
static CRASH_HANDLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CRASH_REPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Mugetsu 2.0.0: called before the process ends normally: if another thread is handling a
/// native crash right now, waits (up to 3 s) until its report is written. Ending the process
/// stops every thread, so a report from another thread was cut off after its first line (the
/// DirectX 12 crash while closing happened on wgpu's drop thread while the main thread finished
/// closing).
pub(super) fn wait_for_crash_report() {
    use std::sync::atomic::Ordering;
    let started = std::time::Instant::now();
    while CRASH_HANDLING.load(Ordering::SeqCst)
        && !CRASH_REPORTED.load(Ordering::SeqCst)
        && started.elapsed() < std::time::Duration::from_secs(3)
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

pub(super) fn install_crash_handler() {
    use windows_sys::Win32::System::Diagnostics::Debug::SetUnhandledExceptionFilter;
    // SAFETY: `crash_filter` has the signature Windows expects and stays valid for the whole
    // process lifetime.
    unsafe { SetUnhandledExceptionFilter(Some(crash_filter)) };
}

unsafe extern "system" fn crash_filter(
    info: *const windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS,
) -> i32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    const EXCEPTION_EXECUTE_HANDLER: i32 = 1;
    const EXCEPTION_CONTINUE_EXECUTION: i32 = -1;
    const EXCEPTION_NONCONTINUABLE: u32 = 1;
    const EXCEPTION_ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;

    // Turu: software exceptions whose code isn't a warning or an error (the top bit clear:
    // "success" or "informational" severity) aren't crashes, but notifications that the code
    // raising them expects to be ignored without a debugger. DirectX raises 0x87A and 0x87D in
    // KERNELBASE.dll this way on some PCs, which used to end Turu with a "crashed" message.
    // Carry on after the RaiseException call instead.
    // SAFETY: Windows passes a valid EXCEPTION_POINTERS with a valid exception record.
    let (code, flags) = unsafe {
        let record = &*(*info).ExceptionRecord;
        (record.ExceptionCode as u32, record.ExceptionFlags)
    };
    if code & 0x8000_0000 == 0 && flags & EXCEPTION_NONCONTINUABLE == 0 {
        static IGNORED: AtomicU32 = AtomicU32::new(0);
        if IGNORED.fetch_add(1, Ordering::Relaxed) < 10 {
            tracing::warn!("Ignored a non-fatal exception 0x{code:08X}");
        }
        return EXCEPTION_CONTINUE_EXECUTION;
    }

    // Turu: Windows is unloading the DLLs because Turu is already exiting (`ExitProcess`, then
    // `LdrShutdownProcess`). TURU-DESKTOP-4: after Turu's window closed, DXGI's own shutdown code
    // raised 0x87A as a non-continuable exception, so the check above let it through and the
    // user got a "crashed" box and a report for closing Turu. Nothing is lost by ending now:
    // end quietly, as the exit was going to, with its exit code if Windows has recorded it yet
    // (`--headless` exits with 75 for its service to install an update), else 0.
    if dll_shutdown_in_progress() {
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, GetExitCodeProcess, TerminateProcess,
        };
        const STILL_ACTIVE: u32 = 259;
        // SAFETY: the current process's pseudo-handle, never closed; `exit_code` outlives the call.
        unsafe {
            let mut exit_code = STILL_ACTIVE;
            if GetExitCodeProcess(GetCurrentProcess(), &mut exit_code) == 0
                || exit_code == STILL_ACTIVE
            {
                exit_code = 0;
            }
            TerminateProcess(GetCurrentProcess(), exit_code);
        }
        return EXCEPTION_EXECUTE_HANDLER;
    }

    if CRASH_HANDLING.swap(true, Ordering::SeqCst) {
        // Another thread crashed too (or this one crashed again inside the handler): leave the
        // first report on screen; the process ends when it is closed.
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
    }

    // SAFETY: as above.
    let address = unsafe { (*(*info).ExceptionRecord).ExceptionAddress as usize };
    let module = module_at(address);
    let in_mugetsu = module.as_ref().is_none_or(|module| module.is_main_exe);
    let file_name = module.as_ref().map_or_else(
        || "an unknown module".to_string(),
        |module| {
            module.path.file_name().map_or_else(
                || module.path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
        },
    );
    let vulkan_starting = crate::mugetsu::vulkan_starting();
    let dx12_starting = crate::mugetsu::dx12_starting();
    let dx12_active = crate::mugetsu::dx12_active();
    let module_path = module.as_ref().map_or_else(
        || "an unknown module".to_string(),
        |m| m.path.display().to_string(),
    );
    let offset = module.as_ref().map_or(0, |m| m.offset);
    // SAFETY: plain query.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let record = format!(
        "fatal native crash: exception 0x{code:08X} in {module_path} at offset 0x{offset:X} \
        (thread {thread}, {}, Vulkan starting: {vulkan_starting}, DirectX 12 starting: \
        {dx12_starting}, DirectX 12 active: {dx12_active})",
        crate::mugetsu::exit_phase()
    );
    // AQW build (Mugetsu 2.0.0): the record goes into the report in the crash folder right here,
    // before anything that could hang: the log is written by another thread, which doesn't get
    // to it when the process ends right after, or is gone already when the crash is during
    // shutdown. Then the stack as module and offset (safe at any time), then the log, with the
    // symbolized stack when not shutting down (looking symbols up while Windows unloads DLLs
    // can hang). Turu: the report is the crash notice's at the next start, which also sends it
    // if the user agreed to crash reports.
    let mut report = crate::crash_uploads::NativeReport::create(
        &format!("Turu crashed: exception 0x{code:08X} in {file_name}"),
        &record,
    );
    let stack = raw_stack();
    report.add(&stack);
    CRASH_REPORTED.store(true, Ordering::SeqCst);
    if crate::mugetsu::exiting() {
        tracing::error!("{record}\n{stack}");
    } else {
        let backtrace = std::backtrace::Backtrace::force_capture();
        report.add(&format!("stack:\n{backtrace}"));
        tracing::error!("{record}\n{backtrace}");
    }
    let where_saved = report.path().map_or_else(
        || "ruffle.log".to_string(),
        |path| format!("{} and ruffle.log", path.display()),
    );

    // Turu: a process tab's client (`--client`) has no window and nobody to answer a box, and its
    // "start again" would start a stray client: the shell starts it again by itself, and after a
    // crash saved here while its graphics API started, the new client takes the other one
    // (`mugetsu::automatic_graphics`). The shell stays on its own until it starts again, so that
    // tab's pictures are copied instead of shared until then.
    if CLIENT.load(Ordering::Relaxed) {
        if let Some(module) = module.as_ref() {
            if vulkan_starting && module.is_graphics_driver() {
                crate::mugetsu::save_vulkan_crash(&module.path);
            } else if !crate::mugetsu::exiting()
                && (dx12_starting || dx12_active)
                && (module.is_graphics_driver() || module.is_direct3d())
            {
                let vulkan_crashed = crate::mugetsu::vulkan_crashed_before().is_some();
                let should_record_dx12 =
                    !vulkan_crashed || crate::mugetsu::dx12_crashed_before().is_none();
                if should_record_dx12 {
                    if dx12_starting {
                        crate::mugetsu::save_dx12_crash(&module.path);
                    } else if dx12_active {
                        // Turu: TURU-DESKTOP-9 — Intel's Kaby Lake DX12 driver (`igd12um64kbl.dll`)
                        // crashes mid-session after the startup window. Switch to Vulkan on the
                        // second runtime crash in the same driver file within 24 hours (or record
                        // the dual-backend crash state if Vulkan has also crashed).
                        crate::mugetsu::record_dx12_runtime_crash(&module.path);
                    }
                }
            }
        }
    } else if code == EXCEPTION_ILLEGAL_INSTRUCTION && in_mugetsu {
        message_box(
            // (Mugetsu 1.7.0: it said the processor lacked AVX2, true of builds made for it;
            // Turu is built for any 64-bit processor.)
            &format!(
                "Turu has to close: it ran into an instruction this PC's processor doesn't have. \
                That shouldn't happen on a 64-bit processor, so please report it, with the file \
                {where_saved}."
            ),
            false,
        );
    } else if vulkan_starting
        && let Some(module) = module.as_ref().filter(|module| module.is_graphics_driver())
    {
        let dx12_crashed = crate::mugetsu::dx12_crashed_before();
        crate::mugetsu::save_vulkan_crash(&module.path);
        let text =
            crate::mugetsu::vulkan_startup_crash_message(&file_name, dx12_crashed.as_deref());
        let restart = message_box(&text, true);
        if restart {
            start_again();
        }
    } else if dx12_starting
        && !crate::mugetsu::exiting()
        && let Some(module) = module
            .as_ref()
            .filter(|module| module.is_graphics_driver() || module.is_direct3d())
    {
        if let Some(vulkan_crashed) = crate::mugetsu::vulkan_crashed_before() {
            if crate::mugetsu::dx12_crashed_before().is_none() {
                crate::mugetsu::save_dx12_crash(&module.path);
            }
            let text = crate::mugetsu::both_graphics_crashed_message(
                code,
                &file_name,
                &vulkan_crashed,
                &where_saved,
                crate::mugetsu::Dx12CrashStage::Startup,
            );
            message_box(&text, false);
        } else {
            crate::mugetsu::save_dx12_crash(&module.path);
            let restart = message_box(
                &format!(
                    "The graphics driver crashed while Turu was starting DirectX 12 (in {file_name}).\n\n\
                    Turu will use Vulkan on this PC instead, which runs about as well but needs \
                    more memory. Turu tries DirectX 12 again by itself after you update your \
                    graphics driver or Windows.\n\n\
                    Click OK to start Turu again."
                ),
                true,
            );
            if restart {
                start_again();
            }
        }
    } else {
        let mut handled = false;
        if dx12_active
            && !crate::mugetsu::exiting()
            && let Some(module) = module
                .as_ref()
                .filter(|module| module.is_graphics_driver() || module.is_direct3d())
        {
            if let Some(vulkan_crashed) = crate::mugetsu::vulkan_crashed_before() {
                let both_crashed = crate::mugetsu::dx12_crashed_before().is_some()
                    || crate::mugetsu::record_dx12_runtime_crash(&module.path);
                if both_crashed {
                    let text = crate::mugetsu::both_graphics_crashed_message(
                        code,
                        &file_name,
                        &vulkan_crashed,
                        &where_saved,
                        crate::mugetsu::Dx12CrashStage::Runtime,
                    );
                    message_box(&text, false);
                    handled = true;
                }
            } else if crate::mugetsu::record_dx12_runtime_crash(&module.path) {
                let restart = message_box(
                    &format!(
                        "The graphics driver crashed repeatedly while using DirectX 12 (in {file_name}).\n\n\
                        Turu will use Vulkan on this PC instead, which runs about as well but needs \
                        more memory. Turu tries DirectX 12 again by itself after you update your \
                        graphics driver or Windows.\n\n\
                        Click OK to start Turu again."
                    ),
                    true,
                );
                if restart {
                    start_again();
                }
                handled = true;
            }
        }
        if !handled {
            let hint = if in_mugetsu {
                String::new()
            } else {
                format!(
                    "It happened inside {file_name}, which isn't part of Turu: usually the \
                    graphics driver, or a program that hooks into games (overlays, recorders). \
                    Updating your graphics driver often fixes it.\n\n"
                )
            };
            message_box(
                &format!(
                    "Turu crashed (error 0x{code:08X} in {file_name}) and has to close.\n\n{hint}\
                    Details were saved to {where_saved} (the log is replaced the next time Turu \
                    starts)."
                ),
                false,
            );
        }
    }
    // End right here: a normal exit runs every DLL's shutdown code, and a crashed graphics
    // driver can hang in its own.
    // SAFETY: terminating the current process (pseudo-handle, never closed).
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        TerminateProcess(GetCurrentProcess(), code);
    }
    EXCEPTION_EXECUTE_HANDLER
}

/// Turu: whether Windows is unloading the DLLs because the process is exiting
/// (`LdrShutdownProcess`, after `ExitProcess`). Only ntdll exports it, hence the link.
fn dll_shutdown_in_progress() -> bool {
    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn RtlDllShutdownInProgress() -> u8;
    }
    // SAFETY: takes nothing and only reads the loader's state.
    unsafe { RtlDllShutdownInProgress() != 0 }
}

/// Mugetsu 2.0.0: the calling thread's stack as module and offset per frame, which needs no
/// symbols (safe while Windows unloads DLLs, unlike `Backtrace`).
fn raw_stack() -> String {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let mut frames = [std::ptr::null_mut::<std::ffi::c_void>(); 62];
    // SAFETY: the buffer and its length match; the hash is optional.
    let count = unsafe {
        RtlCaptureStackBackTrace(
            0,
            frames.len() as u32,
            frames.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    };
    let mut text = String::from("stack (module+offset):\n");
    for frame in &frames[..count as usize] {
        let address = *frame as usize;
        match module_at(address) {
            Some(module) => {
                let name = module.path.file_name().map_or_else(
                    || module.path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                );
                text.push_str(&format!("  {name}+0x{:X}\n", module.offset));
            }
            None => text.push_str(&format!("  0x{address:X}\n")),
        }
    }
    text
}

/// AQW build: `RUFFLE_TEST_NATIVE_CRASH=driver` crashes inside a Windows DLL (counts as a
/// graphics driver crash when `RUFFLE_TEST_DRIVER_FILE` names that DLL, e.g. ntdll.dll),
/// `=own` inside Mugetsu itself, to test `install_crash_handler`.
pub(super) fn test_native_crash() {
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
    match std::env::var("RUFFLE_TEST_NATIVE_CRASH").as_deref() {
        // SAFETY: deliberately invalid: makes kernelbase.dll write to address 8.
        Ok("driver") => unsafe {
            GetModuleFileNameW(std::ptr::null_mut(), 8 as *mut u16, 260);
        },
        // SAFETY: deliberately invalid: writes to address 8.
        Ok("own") => unsafe { std::ptr::write_volatile(8 as *mut u32, 0) },
        _ => {}
    }
}

struct CrashModule {
    path: std::path::PathBuf,
    offset: usize,
    is_main_exe: bool,
}

impl CrashModule {
    /// Graphics drivers are installed in Windows' driver store (a new folder per driver
    /// version); older ones put their Vulkan driver (Intel's igvk64.dll, NVIDIA's nvoglv64.dll,
    /// AMD's amdvlk64.dll) in System32. Only a crash in one of those switches Mugetsu to
    /// DirectX 12; one in an overlay, antivirus or other Windows file doesn't.
    fn is_graphics_driver(&self) -> bool {
        let path = self.path.to_string_lossy().to_ascii_lowercase();
        let file = path.rsplit('\\').next().unwrap_or_default();
        path.contains(r"\driverstore\filerepository\")
            || [
                "igvk64.dll",
                "nvoglv64.dll",
                "amdvlk64.dll",
                "nvwgf2umx.dll",
                "amdxc64.dll",
                "atidxx64.dll",
            ]
            .contains(&file)
            || file.starts_with("igd12")
            || file.starts_with("qcdx12")
            || std::env::var("RUFFLE_TEST_DRIVER_FILE")
                .is_ok_and(|test| test.eq_ignore_ascii_case(file))
    }

    /// Mugetsu 2.0.0: Windows' own Direct3D 12 files: a crash in one of them while DirectX 12
    /// is starting counts as DirectX 12 not working on this PC (see `mugetsu::save_dx12_crash`).
    fn is_direct3d(&self) -> bool {
        let path = self.path.to_string_lossy().to_ascii_lowercase();
        let file = path.rsplit('\\').next().unwrap_or_default();
        DIRECT3D_MODULES
            .iter()
            .any(|name| name.eq_ignore_ascii_case(file))
    }
}

/// Windows' own Direct3D 12 runtime DLLs, checked both for SEH crashes (`CrashModule::is_direct3d`)
/// and as fallbacks when recording a DX12 GPU device loss (`loaded_dx12_module`).
const DIRECT3D_MODULES: [&str; 2] = ["D3D12Core.dll", "d3d12.dll"];

/// Turu: collects the paths of all loaded `MEM_IMAGE` modules in the current process via
/// `VirtualQuery`.
fn loaded_image_modules() -> Vec<std::path::PathBuf> {
    use windows_sys::Win32::System::Memory::{MEM_IMAGE, MEMORY_BASIC_INFORMATION, VirtualQuery};

    let mut modules = Vec::new();
    let mut address: usize = 0;
    let mut last_alloc_base: usize = 0;
    // SAFETY: `MEMORY_BASIC_INFORMATION` is plain data for which all-zero is valid.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    let info_size = size_of::<MEMORY_BASIC_INFORMATION>();
    loop {
        // SAFETY: `info` is a valid writable `MEMORY_BASIC_INFORMATION` of `info_size` bytes.
        let written = unsafe { VirtualQuery(address as *const _, &mut info, info_size) };
        if written == 0 {
            break;
        }
        if info.Type == MEM_IMAGE {
            let alloc_base = info.AllocationBase as usize;
            if alloc_base != 0 && alloc_base != last_alloc_base {
                last_alloc_base = alloc_base;
                if let Some(module) = module_at(alloc_base) {
                    modules.push(module.path);
                }
            }
        }
        if info.RegionSize == 0 {
            break;
        }
        let Some(next) = (info.BaseAddress as usize).checked_add(info.RegionSize) else {
            break;
        };
        if next <= address {
            break;
        }
        address = next;
    }
    modules
}

/// Turu: full path of a module already loaded in this process by DLL name.
fn loaded_module_path(name: &str) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};

    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let mut buffer = [0u16; 1024];
    // SAFETY: `wide` is NUL-terminated UTF-16 that outlives `GetModuleHandleW`; `buffer` and its
    // length match `GetModuleFileNameW`.
    let length = unsafe {
        let module = GetModuleHandleW(wide.as_ptr());
        if module.is_null() {
            return None;
        }
        GetModuleFileNameW(module, buffer.as_mut_ptr(), buffer.len() as u32) as usize
    };
    if length == 0 {
        return None;
    }
    Some(std::ffi::OsString::from_wide(&buffer[..length.min(buffer.len())]).into())
}

/// Turu: resolves the loaded DX12 driver or runtime DLL so `DX12_CRASH_MARKER` expires
/// automatically when the user updates their graphics driver or Windows.
fn loaded_dx12_module(vendor: Option<u32>) -> Option<std::path::PathBuf> {
    let loaded = loaded_image_modules();
    crate::mugetsu::select_dx12_driver_module(
        loaded.iter().map(std::path::PathBuf::as_path),
        vendor,
    )
    .map(std::path::Path::to_path_buf)
    .or_else(|| {
        DIRECT3D_MODULES
            .iter()
            .find_map(|name| loaded_module_path(name))
    })
}

/// Turu: TURU-DESKTOP-6 — wgpu catches `DXGI_ERROR_DEVICE_REMOVED` / `Out of memory` on DirectX 12
/// through its device-lost callback without raising an SEH crash, so `crash_filter` never ran and
/// the shell restarted the tab straight back onto DirectX 12. Record the loss against the loaded
/// graphics driver (or D3D12 runtime) using the same startup and runtime markers as `crash_filter`
/// so repeated DX12 losses fall back to Vulkan until the driver or Windows updates.
pub fn record_dx12_gpu_loss(vendor: Option<u32>) {
    if crate::mugetsu::exiting() || std::env::var_os("TURU_TEST_GPU_LOSS").is_some() {
        return;
    }
    let dx12_starting = crate::mugetsu::dx12_starting();
    let dx12_active = crate::mugetsu::dx12_active();
    if !dx12_starting && !dx12_active {
        return;
    }
    let vulkan_crashed = crate::mugetsu::vulkan_crashed_before();
    if let Some(vulkan) = &vulkan_crashed
        && let Some(dx12) = crate::mugetsu::dx12_crashed_before()
    {
        tracing::warn!(
            "DirectX 12 GPU loss while both DirectX 12 ({}) and Vulkan ({}) have crashed on \
             this PC; staying on DirectX 12 — update your graphics driver",
            dx12.display(),
            vulkan.display()
        );
        return;
    }
    let Some(module) = loaded_dx12_module(vendor) else {
        tracing::warn!(
            "DirectX 12 GPU loss could not be recorded: \
             no loaded graphics driver or D3D12 module found"
        );
        return;
    };
    if let Some(vulkan) = vulkan_crashed {
        if dx12_starting {
            crate::mugetsu::save_dx12_crash(&module);
            tracing::warn!(
                "DirectX 12 GPU loss during startup ({}); Vulkan also crashed on this PC \
                 before ({}) — staying on DirectX 12, update your graphics driver",
                module.display(),
                vulkan.display()
            );
        } else if crate::mugetsu::record_dx12_runtime_crash(&module) {
            tracing::warn!(
                "Repeated DirectX 12 GPU loss ({}); Vulkan also crashed on this PC before ({}) \
                 — staying on DirectX 12, update your graphics driver",
                module.display(),
                vulkan.display()
            );
        } else {
            tracing::warn!(
                "Recorded DirectX 12 runtime GPU loss ({}); Vulkan also crashed on this PC \
                 before ({}) — update your graphics driver",
                module.display(),
                vulkan.display()
            );
        }
        return;
    }
    if dx12_starting {
        crate::mugetsu::save_dx12_crash(&module);
        tracing::warn!(
            "DirectX 12 GPU loss during startup ({}); switching to Vulkan on next start",
            module.display()
        );
    } else if crate::mugetsu::record_dx12_runtime_crash(&module) {
        tracing::warn!(
            "Repeated DirectX 12 GPU loss ({}); switching to Vulkan on next start",
            module.display()
        );
    } else {
        tracing::warn!(
            "Recorded DirectX 12 runtime GPU loss ({}); \
             another within 24 hours will switch to Vulkan",
            module.display()
        );
    }
}

/// The loaded module (exe or DLL) that contains `address`.
fn module_at(address: usize) -> Option<CrashModule> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::HMODULE;
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW,
    };

    let mut module: HMODULE = std::ptr::null_mut();
    let mut buffer = [0u16; 1024];
    // SAFETY: with FROM_ADDRESS the "name" is an address inside the module; UNCHANGED_REFCOUNT
    // means nothing must be released. The buffer pointer and length match.
    let length = unsafe {
        if GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        ) == 0
        {
            return None;
        }
        GetModuleFileNameW(module, buffer.as_mut_ptr(), buffer.len() as u32) as usize
    };
    // SAFETY: a null name returns the handle of the process's exe.
    let main_exe = unsafe { GetModuleHandleW(std::ptr::null()) };
    Some(CrashModule {
        path: std::ffi::OsString::from_wide(&buffer[..length.min(buffer.len())]).into(),
        offset: address.wrapping_sub(module as usize),
        is_main_exe: module == main_exe,
    })
}

/// Shows an error message box; with `ok_cancel`, returns whether OK was clicked.
fn message_box(text: &str, ok_cancel: bool) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDOK, MB_ICONERROR, MB_OK, MB_OKCANCEL, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
    };
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (text, title) = (wide(text), wide("Turu"));
    let buttons = if ok_cancel { MB_OKCANCEL } else { MB_OK };
    // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call.
    let result = unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            buttons | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST,
        )
    };
    result == IDOK
}

/// Starts Mugetsu again with the same command line.
pub fn start_again() {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Environment::GetCommandLineW;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW,
    };
    // SAFETY: GetCommandLineW returns this process's NUL-terminated command line, copied (with
    // its terminator) because CreateProcessW may modify the buffer. The structs are plain data
    // for which all-zero is valid, and the returned handles are closed.
    unsafe {
        let command_line = GetCommandLineW();
        let mut length = 0;
        while *command_line.add(length) != 0 {
            length += 1;
        }
        let mut buffer = std::slice::from_raw_parts(command_line, length + 1).to_vec();
        let mut startup: STARTUPINFOW = std::mem::zeroed();
        startup.cb = size_of::<STARTUPINFOW>() as u32;
        let mut process: PROCESS_INFORMATION = std::mem::zeroed();
        if CreateProcessW(
            std::ptr::null(),
            buffer.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            0,
            std::ptr::null(),
            std::ptr::null(),
            &startup,
            &mut process,
        ) != 0
        {
            CloseHandle(process.hProcess);
            CloseHandle(process.hThread);
        }
    }
}

/// Mugetsu: "Graphics" choices in the window's title-bar menu (right-click the title bar). A
/// different choice is saved and Mugetsu restarts with it. The title bar is drawn by Windows, so
/// this also works when the game itself shows nothing (e.g. a black screen on Vulkan); the other
/// settings are in the game's right-click menu (`gui::context_menu`).
mod graphics_menu {
    use crate::mugetsu::{self, Graphics};
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CallWindowProcW, CheckMenuItem, GWLP_WNDPROC, GetSystemMenu, IDOK,
        MB_ICONQUESTION, MB_OKCANCEL, MF_BYCOMMAND, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING,
        MF_UNCHECKED, MessageBoxW, SetWindowLongPtrW, WM_SYSCOMMAND, WNDPROC,
    };

    // System-menu command ids must keep their low 4 bits clear and stay below 0xF000.
    const AUTOMATIC: usize = 0x1000;
    const VULKAN: usize = 0x1010;
    const DX12: usize = 0x1020;
    const MORE: usize = 0x1040;

    static PREVIOUS_PROC: AtomicIsize = AtomicIsize::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub fn install(hwnd: HWND) {
        if PREVIOUS_PROC.load(Ordering::Relaxed) != 0 {
            return;
        }
        let current = mugetsu::saved_graphics();
        let items = [
            (
                AUTOMATIC,
                "Graphics: Automatic (recommended)",
                current.is_none(),
            ),
            (
                VULKAN,
                "Graphics: Vulkan",
                current == Some(Graphics::Vulkan),
            ),
            (
                DX12,
                "Graphics: DirectX 12",
                current == Some(Graphics::Dx12),
            ),
        ];
        // SAFETY: `hwnd` is our live window, on its own thread; the strings outlive the calls.
        // The replaced window procedure is kept and called for everything else.
        unsafe {
            let menu = GetSystemMenu(hwnd, 0);
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            for (id, text, checked) in items {
                let text = wide(text);
                let flags = MF_STRING | if checked { MF_CHECKED } else { 0 };
                AppendMenuW(menu, flags, id, text.as_ptr());
            }
            // Turu: a process tab's client has no right-click menu; Options has its settings.
            let text = wide(if crate::shell::running() {
                "More settings: Options > Application"
            } else {
                "More settings: right-click the game"
            });
            AppendMenuW(menu, MF_STRING | MF_GRAYED, MORE, text.as_ptr());
            let previous = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, window_proc as *const () as isize);
            PREVIOUS_PROC.store(previous, Ordering::Relaxed);
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_SYSCOMMAND {
            let choice = match wparam & 0xFFF0 {
                AUTOMATIC => Some(None),
                VULKAN => Some(Some(Graphics::Vulkan)),
                DX12 => Some(Some(Graphics::Dx12)),
                _ => None,
            };
            if let Some(choice) = choice {
                choose(hwnd, choice);
                return 0;
            }
        }
        // SAFETY: the previous procedure of this window, as `SetWindowLongPtrW` returned it.
        unsafe {
            let previous: WNDPROC = std::mem::transmute(PREVIOUS_PROC.load(Ordering::Relaxed));
            CallWindowProcW(previous, hwnd, message, wparam, lparam)
        }
    }

    /// The menu's check marks as the settings are now (also changed in the game's menu).
    pub(super) fn sync_checks(hwnd: HWND) {
        let current = mugetsu::saved_graphics();
        // SAFETY: `hwnd` is our live window; its system menu exists while it does.
        unsafe {
            let menu = GetSystemMenu(hwnd, 0);
            if !menu.is_null() {
                for (id, checked) in [
                    (AUTOMATIC, current.is_none()),
                    (VULKAN, current == Some(Graphics::Vulkan)),
                    (DX12, current == Some(Graphics::Dx12)),
                ] {
                    let state = if checked { MF_CHECKED } else { MF_UNCHECKED };
                    CheckMenuItem(menu, id as u32, MF_BYCOMMAND | state);
                }
            }
        }
    }

    pub(super) fn choose(hwnd: HWND, choice: Option<Graphics>) {
        if choice == mugetsu::saved_graphics() {
            return;
        }
        let name = choice.map_or("Automatic", Graphics::name);
        let text = wide(&format!(
            "Turu will restart to use {name} graphics.\n\n\
             You can switch again any time: {}.",
            if crate::shell::running() {
                "the title bar, or Options > Application"
            } else {
                "right-click the game or the title bar"
            }
        ));
        let title = wide("Turu");
        // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call.
        let answer = unsafe {
            MessageBoxW(
                hwnd,
                text.as_ptr(),
                title.as_ptr(),
                MB_OKCANCEL | MB_ICONQUESTION,
            )
        };
        if answer != IDOK {
            return;
        }
        mugetsu::save_graphics(choice);
        tracing::info!("Graphics changed to {name}; starting Turu again");
        // Turu: the other clients' Butler drops the accounts at once.
        crate::turu::close_butlers();
        super::start_again();
        std::process::exit(0);
    }
}

fn hwnd_of(window: &winit::window::Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as _),
        _ => None,
    }
}

pub fn add_graphics_menu(window: &winit::window::Window) {
    if let Some(hwnd) = hwnd_of(window) {
        graphics_menu::install(hwnd);
    }
}

/// Mugetsu: a graphics choice from the game's right-click menu (asks, then restarts).
pub fn choose_graphics(window: &winit::window::Window, choice: Option<crate::mugetsu::Graphics>) {
    if let Some(hwnd) = hwnd_of(window) {
        graphics_menu::choose(hwnd, choice);
    }
}

/// Mugetsu: the title-bar menu's check marks after a change in the game's right-click menu.
pub fn sync_menu_checks(window: &winit::window::Window) {
    if let Some(hwnd) = hwnd_of(window) {
        graphics_menu::sync_checks(hwnd);
    }
}
