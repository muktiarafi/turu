use super::*;

/// [`patch_swf_with`] with the default options.
fn patch_swf(input: &[u8]) -> Result<(Vec<u8>, Report)> {
    patch_swf_with(input, Options::default())
}

/// [`patch_abc_with`] with the default options.
fn patch_abc(abc: &mut AbcFile, report: &mut Report) -> Result<bool> {
    patch_abc_with(abc, Options::default(), report)
}
use swf::avm2::types::{Class, Instance, LookupSwitch, Method, MethodBody, MethodFlags};

fn encode(ops: &[Op]) -> Vec<u8> {
    let mut code = Vec::new();
    let mut writer = Writer::new(&mut code);
    for op in ops {
        writer.write_op(op).unwrap();
    }
    code
}

/// An ABC block with one method whose body is `ops`. `names` are QNames as (package, name):
/// multinames 1, 2, ... Classes are declared for each name in `classes` (by multiname index).
fn abc_with(
    names: &[(&str, &str)],
    classes: &[u32],
    ops: &[Op],
    exceptions: Vec<Exception>,
) -> AbcFile {
    let mut strings: Vec<Vec<u8>> = Vec::new();
    let mut namespaces = Vec::new();
    let string_index = |s: &str, strings: &mut Vec<Vec<u8>>| match strings
        .iter()
        .position(|x| x == s.as_bytes())
    {
        Some(i) => i as u32 + 1,
        None => {
            strings.push(s.as_bytes().to_vec());
            strings.len() as u32
        }
    };
    let mut multinames = Vec::new();
    for (package, name) in names {
        let package = string_index(package, &mut strings);
        let ns = Namespace::Package(Index::new(package));
        let ns = match namespaces.iter().position(|n| *n == ns) {
            Some(i) => i as u32 + 1,
            None => {
                namespaces.push(ns);
                namespaces.len() as u32
            }
        };
        let name = string_index(name, &mut strings);
        multinames.push(Multiname::QName {
            namespace: Index::new(ns),
            name: Index::new(name),
        });
    }
    let instances = classes
        .iter()
        .map(|&name| Instance {
            name: Index::new(name),
            super_name: Index::new(0),
            is_sealed: false,
            is_final: false,
            is_interface: false,
            protected_namespace: None,
            interfaces: vec![],
            init_method: Index::new(0),
            traits: vec![],
        })
        .collect();
    let classes = classes
        .iter()
        .map(|_| Class {
            init_method: Index::new(0),
            traits: vec![],
        })
        .collect();
    AbcFile {
        major_version: 46,
        minor_version: 16,
        constant_pool: ConstantPool {
            ints: vec![],
            uints: vec![],
            doubles: vec![],
            strings,
            namespaces,
            namespace_sets: vec![],
            multinames,
        },
        methods: vec![Method {
            name: Index::new(0),
            params: vec![],
            return_type: Index::new(0),
            flags: MethodFlags::empty(),
            body: Some(Index::new(0)),
        }],
        metadata: vec![],
        instances,
        classes,
        scripts: vec![],
        method_bodies: vec![MethodBody {
            method: Index::new(0),
            max_stack: 3,
            num_locals: 2,
            init_scope_depth: 0,
            max_scope_depth: 1,
            code: encode(ops),
            exceptions,
            traits: vec![],
        }],
    }
}

fn ops_of(abc: &AbcFile) -> Vec<Op> {
    decode(&abc.method_bodies[0].code)
        .unwrap()
        .into_iter()
        .map(|d| d.op)
        .collect()
}

/// The instruction a branch at `index` lands on.
fn branch_target(code: &[u8], index: usize) -> usize {
    let ops = decode(code).unwrap();
    let mut op = ops[index].op.clone();
    let offset = *branch_offset(&mut op).unwrap() as i64;
    let target = (ops[index].pos + ops[index].len) as i64 + offset;
    ops.iter()
        .position(|d| d.pos as i64 == target)
        .expect("lands on an instruction")
}

/// Loader (1), AirLoader (2), SwfLoaderPatch (3), with the last two declared as classes.
const LOADERS: [(&str, &str); 3] = [
    ("flash.display", "Loader"),
    ("types", "AirLoader"),
    ("types", "SwfLoaderPatch"),
];

#[test]
fn makes_new_loader_an_air_loader() {
    let ops = [
        Op::GetLocal { index: 0 },
        Op::FindPropStrict {
            index: Index::new(1),
        },
        Op::ConstructProp {
            index: Index::new(1),
            num_args: 0,
        },
        Op::InitProperty {
            index: Index::new(1),
        },
        // Not a construction: a type check stays a Loader's.
        Op::GetLocal { index: 1 },
        Op::GetLex {
            index: Index::new(1),
        },
        Op::IsTypeLate,
        Op::ReturnValue,
    ];
    let mut abc = abc_with(&LOADERS, &[2, 3], &ops, vec![]);
    let mut report = Report::default();
    assert!(patch_abc(&mut abc, &mut report).unwrap());
    assert!(report.has_air_loader);
    assert_eq!(report.swapped.len(), 1);
    assert_eq!(report.problem(), None);
    let mut expected = ops.to_vec();
    expected[1] = Op::FindPropStrict {
        index: Index::new(2),
    };
    expected[2] = Op::ConstructProp {
        index: Index::new(2),
        num_args: 0,
    };
    assert_eq!(ops_of(&abc), expected);
}

/// `AirLoader`'s fetch becomes the host's `TuruURLLoader`; a `URLLoader` elsewhere stays.
#[test]
fn air_loader_fetches_through_the_host() {
    let ops = [
        Op::FindPropStrict {
            index: Index::new(4),
        },
        Op::ConstructProp {
            index: Index::new(4),
            num_args: 0,
        },
        Op::ReturnValue,
    ];
    let names = [
        ("flash.display", "Loader"),
        ("types", "SwfLoaderPatch"),
        ("types", "AirLoader"),
        ("flash.net", "URLLoader"),
    ];
    // The method is the last class's (`abc_with`): AirLoader's.
    let mut abc = abc_with(&names, &[2, 3], &ops, vec![]);
    let mut report = Report::default();
    assert!(patch_abc(&mut abc, &mut report).unwrap());
    assert_eq!(report.problem(), None);
    assert_eq!(report.swapped.len(), 1);
    assert_eq!(report.swapped[0].name, "URLLoader");
    let host = abc
        .constant_pool
        .multinames
        .iter()
        .position(|m| local_name(&abc.constant_pool, m) == Some(HOST_URL_LOADER))
        .expect("TuruURLLoader added") as u32
        + 1;
    assert_eq!(
        ops_of(&abc)[..2],
        [
            Op::FindPropStrict {
                index: Index::new(host),
            },
            Op::ConstructProp {
                index: Index::new(host),
                num_args: 0,
            },
        ]
    );

    // In another class (here SwfLoaderPatch's method), it stays a URLLoader.
    let mut abc = abc_with(&names, &[3, 2], &ops, vec![]);
    let mut report = Report::default();
    assert!(!patch_abc(&mut abc, &mut report).unwrap());
}

#[test]
fn no_air_loader_no_swap() {
    let ops = [
        Op::FindPropStrict {
            index: Index::new(1),
        },
        Op::ConstructProp {
            index: Index::new(1),
            num_args: 0,
        },
        Op::ReturnValue,
    ];
    let mut abc = abc_with(&LOADERS, &[], &ops, vec![]);
    let mut report = Report::default();
    assert!(!patch_abc(&mut abc, &mut report).unwrap());
    assert!(report.problem().is_some());

    // Another package's Loader isn't flash.display's.
    let names = [
        ("game", "Loader"),
        ("types", "AirLoader"),
        ("types", "SwfLoaderPatch"),
    ];
    let mut abc = abc_with(&names, &[2, 3], &ops, vec![]);
    assert!(!patch_abc(&mut abc, &mut report).unwrap());
}

#[test]
fn drops_allow_domain_and_keeps_branches_on_their_instructions() {
    let ops = [
        Op::GetLocal { index: 1 },  // 0
        Op::IfFalse { offset: 10 }, // 1..5, to ReturnVoid
        Op::GetLex {
            index: Index::new(1),
        }, // 5..7, Security
        Op::PushNull,               // 7
        Op::CallPropVoid {
            index: Index::new(2),
            num_args: 1,
        }, // 8..11, allowDomain
        Op::Jump { offset: -15 },   // 11..15, to GetLocal 1
        Op::ReturnVoid,             // 15
    ];
    let names = [("flash.system", "Security"), ("", "allowDomain")];
    let code = encode(&ops);
    assert_eq!(branch_target(&code, 1), 6);
    assert_eq!(branch_target(&code, 5), 0);

    let mut abc = abc_with(&names, &[], &ops, vec![]);
    let mut report = Report::default();
    assert!(patch_abc(&mut abc, &mut report).unwrap());
    assert_eq!(report.dropped.len(), 1);
    let patched = ops_of(&abc);
    assert_eq!(
        patched,
        [
            Op::GetLocal { index: 1 },
            Op::IfFalse { offset: 0 }, // checked below
            Op::GetLex {
                index: Index::new(1)
            },
            Op::PushNull,
            Op::Pop,
            Op::Pop,
            Op::Jump { offset: 0 },
            Op::ReturnVoid,
        ]
        .iter()
        .zip(&patched)
        .map(
            |(want, got)| if branch_offset(&mut want.clone()).is_some() {
                got.clone()
            } else {
                want.clone()
            }
        )
        .collect::<Vec<_>>()
    );
    let code = &abc.method_bodies[0].code;
    assert_eq!(branch_target(code, 1), 7);
    assert_eq!(branch_target(code, 6), 0);
    assert_eq!(abc.method_bodies[0].max_stack, 4);
}

#[test]
fn a_used_result_becomes_undefined() {
    let ops = [
        Op::GetLex {
            index: Index::new(1),
        },
        Op::PushNull,
        Op::CallProperty {
            index: Index::new(2),
            num_args: 1,
        },
        Op::ReturnValue,
    ];
    let mut abc = abc_with(
        &[("flash.system", "Security"), ("", "allowInsecureDomain")],
        &[],
        &ops,
        vec![],
    );
    let mut report = Report::default();
    assert!(patch_abc(&mut abc, &mut report).unwrap());
    assert_eq!(
        ops_of(&abc),
        [
            Op::GetLex {
                index: Index::new(1)
            },
            Op::PushNull,
            Op::Pop,
            Op::Pop,
            Op::PushUndefined,
            Op::ReturnValue
        ]
    );
}

#[test]
fn moves_exception_ranges_and_switch_targets() {
    let ops = vec![
        Op::GetLex {
            index: Index::new(1),
        }, // 0..2
        Op::PushNull, // 2
        Op::CallPropVoid {
            index: Index::new(2),
            num_args: 1,
        }, // 3..6
        Op::GetLocal { index: 1 }, // 6
        Op::LookupSwitch(Box::new(LookupSwitch {
            // 7..15
            default_offset: 8,            // -> 15
            case_offsets: vec![9].into(), // -> 16
        })),
        Op::ReturnVoid, // 15
        Op::ReturnVoid, // 16
    ];
    let exception = Exception {
        from_offset: 0,
        to_offset: 6,
        target_offset: 16,
        variable_name: Index::new(0),
        type_name: Index::new(0),
    };
    let names = [("flash.system", "Security"), ("", "allowDomain")];
    let mut abc = abc_with(&names, &[], &ops, vec![exception]);
    let mut report = Report::default();
    assert!(patch_abc(&mut abc, &mut report).unwrap());

    let body = &abc.method_bodies[0];
    let decoded = decode(&body.code).unwrap();
    let at = |pos: u32| {
        decoded
            .iter()
            .position(|d| d.pos == pos as usize)
            .expect("an instruction start")
    };
    let get_local_1 = decoded
        .iter()
        .position(|d| d.op == Op::GetLocal { index: 1 })
        .unwrap();
    let switch = get_local_1 + 1;
    let Op::LookupSwitch(table) = &decoded[switch].op else {
        panic!("no switch")
    };
    let base = decoded[switch].pos as i64;
    assert_eq!(at((base + table.default_offset as i64) as u32), switch + 1);
    assert_eq!(at((base + table.case_offsets[0] as i64) as u32), switch + 2);
    let exception = &body.exceptions[0];
    assert_eq!(at(exception.from_offset), 0);
    assert_eq!(at(exception.to_offset), get_local_1);
    assert_eq!(at(exception.target_offset), switch + 2);
}

/// The real client: `TURU_GAME_SWF=/path/to/Game.swf cargo test -p turu_air_patch -- --nocapture`.
#[test]
fn patches_the_real_game() {
    let Ok(path) = std::env::var("TURU_GAME_SWF") else {
        eprintln!("TURU_GAME_SWF not set, skipped");
        return;
    };
    let input = std::fs::read(&path).unwrap();
    let (output, report) = patch_swf(&input).unwrap();
    assert_eq!(report.problem(), None, "{report:#?}");
    assert!(!report.swapped.is_empty());

    // Patching it again finds nothing left to change, and every body decodes.
    let (_, again) = patch_swf(&output).unwrap();
    assert_eq!(again.swapped, vec![]);
    assert_eq!(again.dropped, vec![]);
    assert_eq!(again.visual_guards, vec![]);
    assert!(!again.changed());
    let buf = swf::decompress_swf(&output[..]).unwrap();
    let parsed = swf::parse_swf(&buf).unwrap();
    let mut bodies = 0;
    for tag in &parsed.tags {
        if let swf::Tag::DoAbc2(do_abc) = tag {
            let abc = Reader::new(do_abc.data).read().unwrap();
            for body in &abc.method_bodies {
                decode(&body.code).unwrap();
                bodies += 1;
            }
        }
    }
    eprintln!(
        "{} ABC blocks, {bodies} bodies; swapped {}, dropped {}, visual_guards {}; {} -> {} bytes",
        report.abc_blocks,
        report.swapped.len(),
        report.dropped.len(),
        report.visual_guards.len(),
        input.len(),
        output.len()
    );

    let shared = Options { shared_stage: true };
    let (shared_output, shared_report) = patch_swf_with(&input, shared).unwrap();
    assert_eq!(shared_report.problem(), None, "{shared_report:#?}");
    assert_eq!(shared_report.packet_hooks.len(), 3, "{shared_report:#?}");
    assert_eq!(shared_report.visual_guards.len(), 5, "{shared_report:#?}");
    let guard_names: Vec<&str> = shared_report
        .visual_guards
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    for expected in [
        "queueSpFX",
        "castSpellFX",
        "showActionImpact",
        "showAuraImpact",
        "queueAnim",
    ] {
        assert!(
            guard_names.contains(&expected),
            "missing visual guard {expected}: {guard_names:?}"
        );
    }
    let shared_buf = swf::decompress_swf(&shared_output[..]).unwrap();
    let shared_parsed = swf::parse_swf(&shared_buf).unwrap();
    for tag in &shared_parsed.tags {
        if let swf::Tag::DoAbc2(do_abc) = tag {
            let abc = Reader::new(do_abc.data).read().unwrap();
            for body in &abc.method_bodies {
                decode(&body.code).unwrap();
            }
        }
    }
    let (_, again_shared) = patch_swf_with(&shared_output, shared).unwrap();
    assert!(!again_shared.changed(), "{again_shared:#?}");
}

/// The client's own `ExternalInterface` calls stay as they are. (VibeSkua's SWF once had them
/// routed through the host; this guards against that coming back.)
#[test]
fn the_client_keeps_its_external_interface() {
    let ops = [
        Op::GetLex {
            index: Index::new(1),
        },
        Op::ReturnValue,
    ];
    let mut abc = abc_with(
        &[("flash.external", "ExternalInterface")],
        &[],
        &ops,
        vec![],
    );
    let mut report = Report::default();
    assert!(!patch_abc(&mut abc, &mut report).unwrap());
}

#[test]
fn shared_stage_finds_each_clients_game() {
    let ops = [
        Op::GetLocal { index: 0 },
        Op::GetProperty {
            index: Index::new(1),
        }, // this.stage
        Op::PushByte { value: 0 },
        Op::CallProperty {
            index: Index::new(2),
            num_args: 1,
        }, // getChildAt(0)
        Op::Pop,
        Op::GetLex {
            index: Index::new(1),
        }, // stage, through the scope
        Op::PushByte { value: 0 },
        Op::CallProperty {
            index: Index::new(2),
            num_args: 1,
        },
        Op::ReturnValue,
    ];
    let names = [("", "stage"), ("", "getChildAt")];
    let shared = Options { shared_stage: true };
    // Without the option, nothing changes.
    let mut abc = abc_with(&names, &[], &ops, vec![]);
    let mut report = Report::default();
    assert!(!patch_abc(&mut abc, &mut report).unwrap());

    let mut report = Report::default();
    assert!(patch_abc_with(&mut abc, shared, &mut report).unwrap());
    assert_eq!(report.stage_roots.len(), 2);
    assert_eq!(report.stage_missed, vec![]);
    let pool = &abc.constant_pool;
    let name = |index: &Index<Multiname>| {
        local_name(pool, &pool.multinames[index.0 as usize - 1]).unwrap()
    };
    let got: Vec<String> = decode(&abc.method_bodies[0].code)
        .unwrap()
        .into_iter()
        .map(|d| match d.op {
            Op::GetLex { index } => format!("getlex {}", name(&index)),
            Op::GetProperty { index } => format!("getproperty {}", name(&index)),
            Op::FindPropStrict { index } => format!("findpropstrict {}", name(&index)),
            Op::CallProperty { index, num_args } => format!("call {} {num_args}", name(&index)),
            op => format!("{op:?}"),
        })
        .collect();
    assert_eq!(
        got,
        [
            "GetLocal { index: 0 }",
            "getlex TuruStage",
            "Swap",
            "call rootOf 1",
            "Pop",
            "findpropstrict stage",
            "getlex TuruStage",
            "Swap",
            "call rootOf 1",
            "ReturnValue",
        ]
    );
}

#[test]
fn shared_stage_leaves_a_site_a_branch_lands_in() {
    let ops = [
        Op::GetLocal { index: 0 },
        Op::GetProperty {
            index: Index::new(1),
        },
        Op::Jump { offset: 0 }, // lands on the next instruction: the `0`
        Op::PushByte { value: 0 },
        Op::CallProperty {
            index: Index::new(2),
            num_args: 1,
        },
        Op::ReturnValue,
    ];
    // The jump sits between `stage` and `0`, so the pattern isn't there; put it right after.
    let ops = [
        ops[0].clone(),
        ops[2].clone(),
        ops[1].clone(),
        ops[3].clone(),
        ops[4].clone(),
        ops[5].clone(),
    ];
    let names = [("", "stage"), ("", "getChildAt")];
    let mut abc = abc_with(&names, &[], &ops, vec![]);
    // Point the jump at the `0` (after `getproperty stage`, 2 bytes).
    let decoded = decode(&abc.method_bodies[0].code).unwrap();
    let jump_end = decoded[1].pos + decoded[1].len;
    let zero = decoded[3].pos;
    let mut ops = ops;
    ops[1] = Op::Jump {
        offset: (zero - jump_end) as i32,
    };
    abc.method_bodies[0].code = encode(&ops);
    let mut report = Report::default();
    let shared = Options { shared_stage: true };
    assert!(!patch_abc_with(&mut abc, shared, &mut report).unwrap());
    assert_eq!(report.stage_missed.len(), 1);
}

/// AQW's SWFs on a shared stage: `TURU_STAGE_SWFS=/dir/with/swfs cargo test -p turu_air_patch
/// shared_stage_real -- --nocapture`. Every `stage.getChildAt(0)` is rewritten, and the result
/// patches to nothing more.
#[test]
fn shared_stage_real_swfs() {
    let Ok(dir) = std::env::var("TURU_STAGE_SWFS") else {
        eprintln!("TURU_STAGE_SWFS not set, skipped");
        return;
    };
    let shared = Options { shared_stage: true };
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let input = std::fs::read(&path).unwrap();
        let started = std::time::Instant::now();
        let (output, report) = patch_swf_with(&input, shared).unwrap();
        let took = started.elapsed();
        let (_, again) = patch_swf_with(&output, shared).unwrap();
        assert_eq!(again.stage_roots, vec![], "{}", path.display());
        eprintln!(
            "{}: {} roots, {} missed, {} undecodable, {took:?}, {} -> {} bytes",
            path.file_name().unwrap().to_string_lossy(),
            report.stage_roots.len(),
            report.stage_missed.len(),
            report.undecodable.len(),
            input.len(),
            output.len()
        );
    }
}

#[test]
fn shared_stage_reads_the_mouse_from_the_game() {
    let ops = [
        Op::GetLocal { index: 0 },
        Op::GetProperty {
            index: Index::new(1),
        }, // this.stage
        Op::GetProperty {
            index: Index::new(2),
        }, // .mouseX
        Op::ReturnValue,
    ];
    let names = [("", "stage"), ("", "mouseX")];
    let mut abc = abc_with(&names, &[], &ops, vec![]);
    let mut report = Report::default();
    let shared = Options { shared_stage: true };
    assert!(patch_abc_with(&mut abc, shared, &mut report).unwrap());
    assert_eq!(report.stage_roots.len(), 1);
    let pool = &abc.constant_pool;
    let got: Vec<String> = decode(&abc.method_bodies[0].code)
        .unwrap()
        .into_iter()
        .map(|d| match d.op {
            Op::GetLex { index } | Op::GetProperty { index } | Op::CallProperty { index, .. } => {
                local_name(pool, &pool.multinames[index.0 as usize - 1])
                    .unwrap()
                    .to_owned()
            }
            op => format!("{op:?}"),
        })
        .collect();
    assert_eq!(
        got,
        [
            "GetLocal { index: 0 }",
            "TuruStage",
            "Swap",
            "rootOf",
            "mouseX",
            "ReturnValue"
        ]
    );
}

#[test]
fn shared_stage_routes_sound_keys_and_stage_children_through_the_host() {
    let ops = [
        // snd.play(0, 1, null)
        Op::GetLocal { index: 1 },
        Op::PushByte { value: 0 },
        Op::PushByte { value: 1 },
        Op::PushNull,
        Op::CallProperty {
            index: Index::new(1),
            num_args: 3,
        },
        Op::Pop,
        // stage.addEventListener(KeyboardEvent.KEY_DOWN, this.onKey, false, 0, true)
        Op::GetLex {
            index: Index::new(2),
        },
        Op::GetLex {
            index: Index::new(3),
        },
        Op::GetProperty {
            index: Index::new(4),
        },
        Op::GetLocal { index: 0 },
        Op::GetProperty {
            index: Index::new(5),
        },
        Op::PushFalse,
        Op::PushByte { value: 0 },
        Op::PushTrue,
        Op::CallPropVoid {
            index: Index::new(6),
            num_args: 5,
        },
        // stage.removeEventListener(KeyboardEvent.KEY_DOWN, onKey)
        Op::GetLex {
            index: Index::new(2),
        },
        Op::GetLex {
            index: Index::new(3),
        },
        Op::GetProperty {
            index: Index::new(4),
        },
        Op::GetLex {
            index: Index::new(5),
        },
        Op::CallPropVoid {
            index: Index::new(7),
            num_args: 2,
        },
        // stage.addChild(popup)
        Op::GetLex {
            index: Index::new(2),
        },
        Op::GetLocal { index: 1 },
        Op::CallPropVoid {
            index: Index::new(8),
            num_args: 1,
        },
        // a.addChild(b), with no stage near: left alone
        Op::GetLocal { index: 0 },
        Op::GetLocal { index: 0 },
        Op::GetLocal { index: 0 },
        Op::GetLocal { index: 0 },
        Op::GetLocal { index: 0 },
        Op::GetLocal { index: 0 },
        Op::GetLocal { index: 0 },
        Op::GetLocal { index: 0 },
        Op::GetLocal { index: 0 },
        Op::GetLocal { index: 0 },
        Op::GetLocal { index: 0 },
        Op::GetLocal { index: 1 },
        Op::CallPropVoid {
            index: Index::new(8),
            num_args: 1,
        },
        Op::ReturnVoid,
    ];
    let names = [
        ("", "play"),
        ("", "stage"),
        ("flash.events", "KeyboardEvent"),
        ("", "KEY_DOWN"),
        ("", "onKey"),
        ("", "addEventListener"),
        ("", "removeEventListener"),
        ("", "addChild"),
    ];
    let shared = Options { shared_stage: true };
    let mut abc = abc_with(&names, &[], &ops, vec![]);
    let mut report = Report::default();
    assert!(patch_abc_with(&mut abc, shared, &mut report).unwrap());
    let count = |name: &str| report.stage_hooks.iter().filter(|s| s.name == name).count();
    assert_eq!(count("sound"), 1);
    assert_eq!(count("keys"), 2);
    assert_eq!(count("stageAddChild"), 1);
    assert_eq!(report.stage_missed, vec![]);
    // Two locals of its own for the stage's child (it had 2).
    assert_eq!(abc.method_bodies[0].num_locals, 4);

    let pool = &abc.constant_pool;
    let name = |index: &Index<Multiname>| {
        local_name(pool, &pool.multinames[index.0 as usize - 1])
            .unwrap()
            .to_owned()
    };
    let got: Vec<String> = ops_of(&abc)
        .into_iter()
        .map(|op| match op {
            Op::GetLex { index } => format!("getlex {}", name(&index)),
            Op::GetProperty { index } => format!("getproperty {}", name(&index)),
            Op::CallProperty { index, num_args } => format!("call {} {num_args}", name(&index)),
            Op::CallPropVoid { index, num_args } => format!("callvoid {} {num_args}", name(&index)),
            op => format!("{op:?}"),
        })
        .collect();
    let domain = ["getlex ApplicationDomain", "getproperty currentDomain"];
    let mut expected: Vec<String> = vec![];
    let mut push = |items: &[&str]| expected.extend(items.iter().map(|s| s.to_string()));
    push(&[
        "GetLocal { index: 1 }",
        "PushByte { value: 0 }",
        "PushByte { value: 1 }",
        "PushNull",
    ]);
    push(&["call play 3", "getlex TuruStage", "Swap"]);
    push(&domain);
    push(&["call sound 2", "Pop"]);
    push(&[
        "getlex stage",
        "getlex KeyboardEvent",
        "getproperty KEY_DOWN",
        "GetLocal { index: 0 }",
    ]);
    push(&["getproperty onKey", "getlex TuruStage", "Swap"]);
    push(&domain);
    push(&[
        "call keys 2",
        "PushFalse",
        "PushByte { value: 0 }",
        "PushTrue",
    ]);
    push(&["callvoid addEventListener 5"]);
    push(&[
        "getlex stage",
        "getlex KeyboardEvent",
        "getproperty KEY_DOWN",
        "getlex onKey",
    ]);
    push(&["getlex TuruStage", "Swap"]);
    push(&domain);
    push(&["call keysRemoved 2", "callvoid removeEventListener 2"]);
    push(&["getlex stage", "GetLocal { index: 1 }"]);
    push(&[
        "SetLocal { index: 3 }",
        "SetLocal { index: 2 }",
        "getlex TuruStage",
    ]);
    push(&["GetLocal { index: 2 }", "GetLocal { index: 3 }"]);
    push(&domain);
    push(&[
        "callvoid stageAddChild 3",
        "Kill { index: 2 }",
        "Kill { index: 3 }",
    ]);
    for _ in 0..11 {
        push(&["GetLocal { index: 0 }"]);
    }
    push(&["GetLocal { index: 1 }", "callvoid addChild 1", "ReturnVoid"]);
    assert_eq!(got, expected);

    // Patching it again changes nothing more.
    let before = abc.method_bodies[0].code.clone();
    let mut again = Report::default();
    patch_abc_with(&mut abc, shared, &mut again).unwrap();
    assert_eq!(abc.method_bodies[0].code, before);
    assert_eq!(again.stage_hooks, vec![]);
}

#[test]
fn shared_stage_gives_a_new_application_domain_the_clients_host_swf_as_parent() {
    let ops = [
        // new ApplicationDomain(): only the system's above it
        Op::FindPropStrict {
            index: Index::new(1),
        },
        Op::ConstructProp {
            index: Index::new(1),
            num_args: 0,
        },
        Op::Pop,
        // new ApplicationDomain(ApplicationDomain.currentDomain): left alone
        Op::FindPropStrict {
            index: Index::new(1),
        },
        Op::GetLex {
            index: Index::new(1),
        },
        Op::GetProperty {
            index: Index::new(2),
        },
        Op::ConstructProp {
            index: Index::new(1),
            num_args: 1,
        },
        Op::Pop,
        Op::ReturnVoid,
    ];
    let names = [("flash.system", "ApplicationDomain"), ("", "currentDomain")];
    let shared = Options { shared_stage: true };
    // Without a shared stage nothing changes.
    let mut abc = abc_with(&names, &[], &ops, vec![]);
    let mut report = Report::default();
    assert!(!patch_abc_with(&mut abc, Options::default(), &mut report).unwrap());

    let mut report = Report::default();
    assert!(patch_abc_with(&mut abc, shared, &mut report).unwrap());
    let count = |name: &str| report.stage_hooks.iter().filter(|s| s.name == name).count();
    assert_eq!(count("assetsDomain"), 1);
    assert_eq!(report.stage_hooks.len(), 1);

    let pool = &abc.constant_pool;
    let name = |index: &Index<Multiname>| {
        local_name(pool, &pool.multinames[index.0 as usize - 1])
            .unwrap()
            .to_owned()
    };
    let got: Vec<String> = ops_of(&abc)
        .into_iter()
        .map(|op| match op {
            Op::FindPropStrict { index } => format!("findpropstrict {}", name(&index)),
            Op::GetLex { index } => format!("getlex {}", name(&index)),
            Op::GetProperty { index } => format!("getproperty {}", name(&index)),
            Op::CallProperty { index, num_args } => format!("call {} {num_args}", name(&index)),
            Op::ConstructProp { index, num_args } => {
                format!("construct {} {num_args}", name(&index))
            }
            op => format!("{op:?}"),
        })
        .collect();
    let expected = [
        "findpropstrict ApplicationDomain",
        "getlex TuruStage",
        "getlex ApplicationDomain",
        "getproperty currentDomain",
        "call assetsParent 1",
        "construct ApplicationDomain 1",
        "Pop",
        "findpropstrict ApplicationDomain",
        "getlex ApplicationDomain",
        "getproperty currentDomain",
        "construct ApplicationDomain 1",
        "Pop",
        "ReturnVoid",
    ];
    assert_eq!(got, expected);
    assert_eq!(abc.method_bodies[0].max_stack, 5);

    // Patching it again changes nothing more.
    let before = abc.method_bodies[0].code.clone();
    let mut again = Report::default();
    patch_abc_with(&mut abc, shared, &mut again).unwrap();
    assert_eq!(abc.method_bodies[0].code, before);
    assert_eq!(again.stage_hooks, vec![]);
}

type MethodSpec<'a> = (&'a str, u32, u32, Vec<Op>);
type ClassSpec<'a> = (&'a str, Vec<MethodSpec<'a>>);

/// Builds an ABC block with named classes and methods (`method_name == class_name` is the
/// instance constructor; other names are instance method traits).
fn abc_with_class_methods(extra_names: &[(&str, &str)], class_specs: &[ClassSpec<'_>]) -> AbcFile {
    let mut pool = ConstantPool {
        ints: vec![],
        uints: vec![],
        doubles: vec![],
        strings: vec![],
        namespaces: vec![],
        namespace_sets: vec![],
        multinames: vec![],
    };
    for (package, name) in extra_names {
        add_qname(&mut pool, package, name);
    }
    let mut methods = Vec::new();
    let mut method_bodies = Vec::new();
    let mut instances = Vec::new();
    let mut classes = Vec::new();
    let push_method = |methods: &mut Vec<Method>, body: Option<u32>| -> Index<Method> {
        let index = methods.len() as u32;
        methods.push(Method {
            name: Index::new(0),
            params: vec![],
            return_type: Index::new(0),
            flags: MethodFlags::empty(),
            body: body.map(Index::new),
        });
        Index::new(index)
    };
    for (class_name, specs) in class_specs {
        let class_qname = add_qname(&mut pool, "", class_name);
        let cinit = push_method(&mut methods, None);
        let mut init_method = None;
        let mut traits = Vec::new();
        for (method_name, max_stack, num_locals, ops) in specs {
            let body_index = method_bodies.len() as u32;
            let method_index = push_method(&mut methods, Some(body_index));
            method_bodies.push(MethodBody {
                method: method_index,
                max_stack: *max_stack,
                num_locals: *num_locals,
                init_scope_depth: 0,
                max_scope_depth: 1,
                code: encode(ops),
                exceptions: vec![],
                traits: vec![],
            });
            if method_name == class_name {
                init_method = Some(method_index);
            } else {
                let trait_qname = add_qname(&mut pool, "", method_name);
                traits.push(Trait {
                    name: trait_qname,
                    kind: TraitKind::Method {
                        disp_id: 0,
                        method: method_index,
                    },
                    metadata: vec![],
                    is_final: false,
                    is_override: false,
                });
            }
        }
        let init_method = init_method.unwrap_or_else(|| push_method(&mut methods, None));
        instances.push(Instance {
            name: class_qname,
            super_name: Index::new(0),
            is_sealed: false,
            is_final: false,
            is_interface: false,
            protected_namespace: None,
            interfaces: vec![],
            init_method,
            traits,
        });
        classes.push(Class {
            init_method: cinit,
            traits: vec![],
        });
    }
    AbcFile {
        major_version: 46,
        minor_version: 16,
        constant_pool: pool,
        methods,
        metadata: vec![],
        instances,
        classes,
        scripts: vec![],
        method_bodies,
    }
}

fn ops_of_body(abc: &AbcFile, body_index: usize) -> Vec<Op> {
    decode(&abc.method_bodies[body_index].code)
        .unwrap()
        .into_iter()
        .map(|d| d.op)
        .collect()
}

#[test]
fn guards_avatar_queue_spfx_default_and_shared_stage() {
    let sp_fx = Index::new(1);
    let body_ops = vec![
        Op::GetLocal { index: 0 },
        Op::PushScope,
        Op::GetLocal { index: 0 },
        Op::GetProperty { index: sp_fx },
        Op::Pop,
        Op::ReturnVoid,
    ];

    // Default options: early return when `this.spFX == null`.
    let mut abc = abc_with_class_methods(
        &[("", "spFX")],
        &[("AvatarMC", vec![("queueSpFX", 1, 2, body_ops.clone())])],
    );
    let mut report = Report::default();
    assert!(patch_abc(&mut abc, &mut report).unwrap());
    assert_eq!(
        report.visual_guards,
        vec![Site {
            method: "AvatarMC/queueSpFX".into(),
            name: "queueSpFX".into(),
        }]
    );
    assert_eq!(abc.method_bodies[0].max_stack, 2);
    let patched = ops_of_body(&abc, 0);
    assert_eq!(
        patched,
        vec![
            Op::GetLocal { index: 0 },
            Op::PushScope,
            Op::GetLocal { index: 0 },
            Op::GetProperty { index: sp_fx },
            Op::PushNull,
            Op::Equals,
            Op::IfFalse { offset: 1 },
            Op::ReturnVoid,
            Op::GetLocal { index: 0 },
            Op::GetProperty { index: sp_fx },
            Op::Pop,
            Op::ReturnVoid,
        ]
    );
    assert_eq!(branch_target(&abc.method_bodies[0].code, 6), 8);

    // Idempotent on a second pass.
    let before = abc.method_bodies[0].code.clone();
    let mut again = Report::default();
    assert!(!patch_abc(&mut abc, &mut again).unwrap());
    assert!(!again.changed());
    assert_eq!(abc.method_bodies[0].code, before);

    // Shared stage: early return via `TuruStage.skipAvatarFX(this, ApplicationDomain.currentDomain)`.
    let shared = Options { shared_stage: true };
    let mut abc = abc_with_class_methods(
        &[("", "spFX")],
        &[("AvatarMC", vec![("queueSpFX", 1, 2, body_ops)])],
    );
    let mut report = Report::default();
    assert!(patch_abc_with(&mut abc, shared, &mut report).unwrap());
    assert_eq!(
        report.visual_guards,
        vec![Site {
            method: "AvatarMC/queueSpFX".into(),
            name: "queueSpFX".into(),
        }]
    );
    assert_eq!(abc.method_bodies[0].max_stack, 4);
    let pool = &abc.constant_pool;
    let name = |index: &Index<Multiname>| {
        local_name(pool, &pool.multinames[index.0 as usize - 1]).unwrap()
    };
    let got: Vec<String> = ops_of_body(&abc, 0)
        .into_iter()
        .map(|op| match op {
            Op::GetLex { index } => format!("getlex {}", name(&index)),
            Op::GetProperty { index } => format!("getproperty {}", name(&index)),
            Op::CallProperty { index, num_args } => format!("call {} {num_args}", name(&index)),
            op => format!("{op:?}"),
        })
        .collect();
    assert_eq!(
        got,
        [
            "GetLocal { index: 0 }",
            "PushScope",
            "getlex TuruStage",
            "GetLocal { index: 0 }",
            "getlex ApplicationDomain",
            "getproperty currentDomain",
            "call skipAvatarFX 2",
            "IfFalse { offset: 1 }",
            "ReturnVoid",
            "GetLocal { index: 0 }",
            "getproperty spFX",
            "Pop",
            "ReturnVoid",
        ]
    );
    assert_eq!(branch_target(&abc.method_bodies[0].code, 7), 9);

    let before = abc.method_bodies[0].code.clone();
    let mut again = Report::default();
    assert!(!patch_abc_with(&mut abc, shared, &mut again).unwrap());
    assert!(!again.changed());
    assert_eq!(abc.method_bodies[0].code, before);
}

#[test]
fn shared_stage_hooks_smartfox_only_when_all_three_methods_match() {
    let ctor_ops = vec![Op::GetLocal { index: 0 }, Op::PushScope, Op::ReturnVoid];
    let write_ops = vec![
        Op::GetLocal { index: 0 },
        Op::PushScope,
        Op::GetLocal { index: 1 },
        Op::Pop,
        Op::ReturnVoid,
    ];
    let mut handle_ops = vec![
        Op::GetLocal { index: 0 },
        Op::PushScope,
        Op::GetLocal { index: 1 },
        Op::IfFalse { offset: 0 }, // patched below to target ReturnVoid
        Op::GetLocal { index: 1 },
        Op::Pop,
        Op::ReturnVoid,
    ];
    let shared = Options { shared_stage: true };
    let mut abc = abc_with_class_methods(
        &[],
        &[(
            "SmartFoxClient",
            vec![
                ("SmartFoxClient", 1, 1, ctor_ops.clone()),
                ("writeToSocket", 1, 2, write_ops.clone()),
                ("handleMessage", 1, 2, handle_ops.clone()),
            ],
        )],
    );
    let decoded = decode(&abc.method_bodies[2].code).unwrap();
    let branch_end = decoded[3].pos + decoded[3].len;
    let ret_pos = decoded[6].pos;
    handle_ops[3] = Op::IfFalse {
        offset: (ret_pos - branch_end) as i32,
    };
    abc.method_bodies[2].code = encode(&handle_ops);
    assert_eq!(branch_target(&abc.method_bodies[2].code, 3), 6);

    let mut report = Report::default();
    assert!(patch_abc_with(&mut abc, shared, &mut report).unwrap());
    assert_eq!(
        report.packet_hooks,
        vec![
            Site {
                method: "SmartFoxClient/SmartFoxClient".into(),
                name: "socketHooked".into(),
            },
            Site {
                method: "SmartFoxClient/writeToSocket".into(),
                name: "socketSent".into(),
            },
            Site {
                method: "SmartFoxClient/handleMessage".into(),
                name: "socketReceived".into(),
            },
        ]
    );
    assert_eq!(abc.method_bodies[0].max_stack, 3);
    assert_eq!(abc.method_bodies[1].max_stack, 4);
    assert_eq!(abc.method_bodies[2].max_stack, 4);

    // Jump to `handleMessage`'s `ReturnVoid` now lands on `GetLex TuruStage` before `socketReceived`.
    assert_eq!(branch_target(&abc.method_bodies[2].code, 3), 6);
    let pool = &abc.constant_pool;
    let name = |index: &Index<Multiname>| {
        local_name(pool, &pool.multinames[index.0 as usize - 1]).unwrap()
    };
    let handle_got: Vec<String> = ops_of_body(&abc, 2)
        .into_iter()
        .map(|op| match op {
            Op::GetLex { index } => format!("getlex {}", name(&index)),
            Op::GetProperty { index } => format!("getproperty {}", name(&index)),
            Op::CallPropVoid { index, num_args } => format!("callvoid {} {num_args}", name(&index)),
            Op::IfFalse { .. } => "IfFalse".into(),
            op => format!("{op:?}"),
        })
        .collect();
    assert_eq!(
        handle_got,
        [
            "GetLocal { index: 0 }",
            "PushScope",
            "GetLocal { index: 1 }",
            "IfFalse",
            "GetLocal { index: 1 }",
            "Pop",
            "getlex TuruStage",
            "GetLocal { index: 1 }",
            "getlex ApplicationDomain",
            "getproperty currentDomain",
            "callvoid socketReceived 2",
            "ReturnVoid",
        ]
    );

    // Idempotent on a second pass.
    let before: Vec<Vec<u8>> = abc.method_bodies.iter().map(|b| b.code.clone()).collect();
    let mut again = Report::default();
    assert!(!patch_abc_with(&mut abc, shared, &mut again).unwrap());
    assert!(!again.changed());
    let after: Vec<Vec<u8>> = abc.method_bodies.iter().map(|b| b.code.clone()).collect();
    assert_eq!(after, before);

    // Degrades gracefully (0 hooks) if one of the three methods is missing.
    let mut missing = abc_with_class_methods(
        &[],
        &[(
            "SmartFoxClient",
            vec![
                ("SmartFoxClient", 1, 1, ctor_ops),
                ("writeToSocket", 1, 2, write_ops),
            ],
        )],
    );
    let mut report_missing = Report::default();
    assert!(!patch_abc_with(&mut missing, shared, &mut report_missing).unwrap());
    assert!(report_missing.packet_hooks.is_empty());
}

#[test]
fn shared_stage_guards_world_fx_impacts_and_avatar_anim() {
    let body_ops = vec![
        Op::GetLocal { index: 0 },
        Op::PushScope,
        Op::PushNull,
        Op::Pop,
        Op::ReturnVoid,
    ];
    let shared = Options { shared_stage: true };
    let mut abc = abc_with_class_methods(
        &[],
        &[
            (
                "World",
                vec![
                    ("castSpellFX", 1, 2, body_ops.clone()),
                    ("showActionImpact", 1, 1, body_ops.clone()),
                    ("showAuraImpact", 1, 1, body_ops.clone()),
                ],
            ),
            ("AvatarMC", vec![("queueAnim", 1, 2, body_ops)]),
        ],
    );
    let mut report = Report::default();
    assert!(patch_abc_with(&mut abc, shared, &mut report).unwrap());
    assert_eq!(
        report.visual_guards,
        vec![
            Site {
                method: "World/castSpellFX".into(),
                name: "castSpellFX".into(),
            },
            Site {
                method: "World/showActionImpact".into(),
                name: "showActionImpact".into(),
            },
            Site {
                method: "World/showAuraImpact".into(),
                name: "showAuraImpact".into(),
            },
            Site {
                method: "AvatarMC/queueAnim".into(),
                name: "queueAnim".into(),
            },
        ]
    );
    assert_eq!(abc.method_bodies[0].max_stack, 4);
    assert_eq!(abc.method_bodies[1].max_stack, 3);
    assert_eq!(abc.method_bodies[2].max_stack, 3);
    assert_eq!(abc.method_bodies[3].max_stack, 4);

    // Each guard's `IfFalse { offset: 1 }` jumps right past `ReturnVoid` onto `PushNull`.
    for (body_index, expected_if_false) in [(0, 7), (1, 6), (2, 6), (3, 7)] {
        let ops = ops_of_body(&abc, body_index);
        assert_eq!(ops[expected_if_false], Op::IfFalse { offset: 1 });
        assert_eq!(ops[expected_if_false + 1], Op::ReturnVoid);
        assert_eq!(
            branch_target(&abc.method_bodies[body_index].code, expected_if_false),
            expected_if_false + 2
        );
        assert_eq!(ops[expected_if_false + 2], Op::PushNull);
    }

    // Idempotent on a second pass.
    let before: Vec<Vec<u8>> = abc.method_bodies.iter().map(|b| b.code.clone()).collect();
    let mut again = Report::default();
    assert!(!patch_abc_with(&mut abc, shared, &mut again).unwrap());
    assert!(!again.changed());
    let after: Vec<Vec<u8>> = abc.method_bodies.iter().map(|b| b.code.clone()).collect();
    assert_eq!(after, before);
}
