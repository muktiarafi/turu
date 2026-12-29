//! The Kotlin classes the Rust side calls, and is called from, bound with jni's
//! `bind_java_type!`: each method's name and signature are written once, here, and checked against
//! the class when the app starts ([`check`]), not when the method is first called.

// The macro's expansion calls `AtomicBool::fetch_update`, deprecated in newer Rust; Java methods
// with many parameters (`askCrashUploads`, `status`) get Rust wrappers with as many.
#![allow(deprecated, clippy::too_many_arguments)]

use jni::Env;
use jni::refs::LoaderContext;

jni::bind_java_type! {
    rust_type = Storage,
    rust_type_vis = pub(crate),
    java_type = com.muktiarafi.turu.Storage,
    native_methods_export = false,
    methods {
        static fn save_password(name: JString, password: JString),
        static fn password(name: JString) -> JString,
        static fn delete_password(name: JString),
        static fn write_document(uri: JString, path: JString) -> JString,
    },
    native_methods {
        static raw fn native_init {
            sig = () -> void,
            fn = crate::storage::Java_com_muktiarafi_turu_Storage_nativeInit,
        },
    },
}

jni::bind_java_type! {
    rust_type = TuruActivity,
    rust_type_vis = pub(crate),
    java_type = com.muktiarafi.turu.TuruActivity,
    native_methods_export = false,
    methods {
        fn open_url(url: JString),
        fn share_text(subject: JString, text: JString),
        fn copy_text(text: JString),
        fn clip_text() -> JString,
        fn install_package(path: JString) -> JString,
        fn ask_crash_uploads(
            title: JString,
            message: JString,
            note: JString,
            link: JString,
            link_url: JString,
            no: JString,
            yes: JString,
        ),
        fn prefer_refresh_rate(hz: jfloat),
        fn shell_actions(actions: JString),
    },
    native_methods {
        static raw fn native_keyboard_height {
            sig = (pixels: jint) -> void,
            fn = crate::ui::Java_com_muktiarafi_turu_TuruActivity_nativeKeyboardHeight,
        },
        static raw fn native_cutout {
            sig = (left: jint, right: jint) -> void,
            fn = crate::ui::Java_com_muktiarafi_turu_TuruActivity_nativeCutout,
        },
        static raw fn native_refresh_rate {
            sig = (hz: jfloat) -> void,
            fn = crate::ui::Java_com_muktiarafi_turu_TuruActivity_nativeRefreshRate,
        },
        static raw fn native_package_installed {
            sig = (status: jint, message: JString) -> void,
            fn = crate::platform::Java_com_muktiarafi_turu_TuruActivity_nativePackageInstalled,
        },
        static raw fn native_crash_uploads_answer {
            sig = (answer: jint) -> void,
            fn = crate::platform::Java_com_muktiarafi_turu_TuruActivity_nativeCrashUploadsAnswer,
        },
    },
}

jni::bind_java_type! {
    rust_type = TuruService,
    rust_type_vis = pub(crate),
    java_type = com.muktiarafi.turu.TuruService,
    native_methods_export = false,
    methods {
        static fn crash_uploads_available() -> jboolean,
        static fn set_crash_uploads(on: jboolean),
        static fn panicked(message: JString),
        static fn breadcrumb(category: JString, message: JString),
        static fn alert(kind: jint, title: JString, text: JString),
        static fn gpu_lost(why: JString),
        static fn thermal_status() -> jint,
        static fn power_save() -> jboolean,
        static fn charging() -> jboolean,
        static fn phone_hot(summary: JString),
        static fn transsion() -> jboolean,
    },
}

jni::bind_java_type! {
    rust_type = SlotService,
    rust_type_vis = pub(crate),
    java_type = com.muktiarafi.turu.SlotService,
    native_methods_export = false,
    methods {
        static fn to_shell(json: JString),
        static fn status(
            title: JString,
            text: JString,
            running: jboolean,
            paused: jboolean,
            startable: jboolean,
            awake: jboolean,
            held: jboolean,
        ),
        static fn copy_text(text: JString),
        static fn clip_text() -> JString,
        static fn answered(id: jint, answer: jint),
    },
    native_methods {
        static raw fn native_may_start {
            sig = (
                files_dir: JString,
                slot: jint,
                exit_time: jlong,
                exit_reason: jint,
                exit_status: jint,
            ) -> jboolean,
            fn = crate::slots::Java_com_muktiarafi_turu_SlotService_nativeMayStart,
        },
        static raw fn native_start_slot {
            sig = (
                context: android.content.Context,
                files_dir: JString,
                slot: jint,
                exit_time: jlong,
                exit_reason: jint,
                exit_status: jint,
            ) -> void,
            fn = crate::slots::Java_com_muktiarafi_turu_SlotService_nativeStartSlot,
        },
        static raw fn native_shell_bound {
            sig = () -> void,
            fn = crate::slots::Java_com_muktiarafi_turu_SlotService_nativeShellBound,
        },
        static raw fn native_ask_ready {
            sig = () -> void,
            fn = crate::slots::Java_com_muktiarafi_turu_SlotService_nativeAskReady,
        },
        static raw fn native_from_shell {
            sig = (json: JString) -> void,
            fn = crate::slots::Java_com_muktiarafi_turu_SlotService_nativeFromShell,
        },
        static raw fn native_attach {
            sig = (surface: android.view.Surface, density: jfloat, id: jint) -> void,
            fn = crate::slots::Java_com_muktiarafi_turu_SlotService_nativeAttach,
        },
        static raw fn native_detach {
            sig = (id: jint) -> void,
            fn = crate::slots::Java_com_muktiarafi_turu_SlotService_nativeDetach,
        },
        static raw fn native_resize {
            sig = () -> void,
            fn = crate::slots::Java_com_muktiarafi_turu_SlotService_nativeResize,
        },
        static raw fn native_touch {
            sig = (kind: jint, id: jint, x: jfloat, y: jfloat) -> void,
            fn = crate::slots::Java_com_muktiarafi_turu_SlotService_nativeTouch,
        },
        static raw fn native_trim_memory {
            sig = (level: jint) -> void,
            fn = crate::memory::Java_com_muktiarafi_turu_SlotService_nativeTrimMemory,
        },
        static raw fn native_action {
            sig = (action: JString) -> void,
            fn = crate::notify::Java_com_muktiarafi_turu_SlotService_nativeAction,
        },
        static raw fn native_on_screen {
            sig = (on: jboolean) -> void,
            fn = crate::slots::Java_com_muktiarafi_turu_SlotService_nativeOnScreen,
        },
        static raw fn native_wake_lock {
            sig = (held: jboolean) -> void,
            fn = crate::slots::Java_com_muktiarafi_turu_SlotService_nativeWakeLock,
        },
    },
}

jni::bind_java_type! {
    rust_type = SlotShell,
    rust_type_vis = pub(crate),
    java_type = com.muktiarafi.turu.SlotShell,
    native_methods_export = false,
    native_methods {
        static raw fn native_shell_start {
            sig = (files_dir: JString) -> JString,
            fn = crate::slot_shell::Java_com_muktiarafi_turu_SlotShell_nativeShellStart,
        },
        static raw fn native_from_slot {
            sig = (slot: jint, json: JString) -> JString,
            fn = crate::slot_shell::Java_com_muktiarafi_turu_SlotShell_nativeFromSlot,
        },
        static raw fn native_slot_gone {
            sig = (slot: jint) -> JString,
            fn = crate::slot_shell::Java_com_muktiarafi_turu_SlotShell_nativeSlotGone,
        },
        static raw fn native_ask_usage {
            sig = () -> JString,
            fn = crate::slot_shell::Java_com_muktiarafi_turu_SlotShell_nativeAskUsage,
        },
        static raw fn native_ask_usage_hour {
            sig = () -> JString,
            fn = crate::slot_shell::Java_com_muktiarafi_turu_SlotShell_nativeAskUsageHour,
        },
        static raw fn native_thermal {
            sig = (
                slot: jint,
                status: jint,
                headroom: jfloat,
                battery_saver: jboolean,
                light: jfloat,
                moderate: jfloat,
                severe: jfloat,
            ) -> JString,
            fn = crate::slot_shell::Java_com_muktiarafi_turu_SlotShell_nativeThermal,
        },
    },
}

jni::bind_java_type! {
    rust_type = AccountsPanel,
    rust_type_vis = pub(crate),
    java_type = com.muktiarafi.turu.AccountsPanel,
    native_methods_export = false,
    native_methods {
        static raw fn native_accounts {
            sig = () -> JString,
            fn = crate::shell_accounts::Java_com_muktiarafi_turu_AccountsPanel_nativeAccounts,
        },
        static raw fn native_accounts_do {
            sig = (json: JString) -> JString,
            fn = crate::shell_accounts::Java_com_muktiarafi_turu_AccountsPanel_nativeAccountsDo,
        },
        static raw fn native_servers {
            sig = () -> JString,
            fn = crate::shell_accounts::Java_com_muktiarafi_turu_AccountsPanel_nativeServers,
        },
    },
}

jni::bind_java_type! {
    rust_type = UpdatePanel,
    rust_type_vis = pub(crate),
    java_type = com.muktiarafi.turu.UpdatePanel,
    native_methods_export = false,
    native_methods {
        static raw fn native_update_view {
            sig = () -> JString,
            fn = crate::shell_updates::Java_com_muktiarafi_turu_UpdatePanel_nativeUpdateView,
        },
        static raw fn native_update_check {
            sig = () -> void,
            fn = crate::shell_updates::Java_com_muktiarafi_turu_UpdatePanel_nativeUpdateCheck,
        },
        static raw fn native_update_install {
            sig = () -> JString,
            fn = crate::shell_updates::Java_com_muktiarafi_turu_UpdatePanel_nativeUpdateInstall,
        },
    },
}

/// Looks up every bound class's methods and registers its native methods, through `loader` (a
/// native thread's own class loader doesn't see the app's classes). Each mismatch is logged with
/// what Java said, and the app stops: a mismatch shows the first time a build is started.
pub(crate) fn check(env: &mut Env, loader: &LoaderContext) {
    let checked = [
        ("TuruActivity", TuruActivityAPI::get(env, loader).map(drop)),
        ("TuruService", TuruServiceAPI::get(env, loader).map(drop)),
        ("Storage", StorageAPI::get(env, loader).map(drop)),
        ("SlotService", SlotServiceAPI::get(env, loader).map(drop)),
        ("SlotShell", SlotShellAPI::get(env, loader).map(drop)),
        (
            "AccountsPanel",
            AccountsPanelAPI::get(env, loader).map(drop),
        ),
        ("UpdatePanel", UpdatePanelAPI::get(env, loader).map(drop)),
    ];
    let count = checked.len();
    let failures: Vec<String> = checked
        .into_iter()
        .filter_map(|(class, result)| {
            let e = result.err()?;
            Some(format!("{class}: {}", describe(env, e)))
        })
        .collect();
    if failures.is_empty() {
        tracing::info!("Kotlin bindings checked: {count} classes");
        return;
    }
    for failure in &failures {
        tracing::error!("Kotlin and Rust disagree on {failure}");
    }
    panic!("Kotlin and Rust disagree: {}", failures.join("; "));
}

/// `e`, with the pending Java exception's text (a `NoSuchMethodError` names the method), cleared.
fn describe(env: &mut Env, e: jni::errors::Error) -> String {
    let Some(exception) = env.exception_occurred() else {
        return e.to_string();
    };
    env.exception_clear();
    env.call_method(
        &exception,
        jni::jni_str!("toString"),
        jni::jni_sig!("()Ljava/lang/String;"),
        &[],
    )
    .and_then(|text| text.l())
    .and_then(|text| env.cast_local::<jni::objects::JString>(text))
    .and_then(|text| text.try_to_string(env))
    .unwrap_or_else(|_| e.to_string())
}
