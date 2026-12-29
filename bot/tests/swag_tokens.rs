//! Runs `swagTokenA` of `scripts/core/CoreFarms.ts` against a fake Super Fan Token Shop that
//! charges as the game's does (Sentry TURU-ANDROID-1B: it looped on "Missing Super-Fan Swag Token
//! C (228/240)"). Only the farming and the travel are stubbed; the purchases are the scripts' own.

use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::script;
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

/// Token A to D, as indexes of [`FakeShop::held`]; their item IDs are 1 to 4.
const NAMES: [&str; 4] = [
    "Super-Fan Swag Token A",
    "Super-Fan Swag Token B",
    "Super-Fan Swag Token C",
    "Super-Fan Swag Token D",
];
/// How many of the next token one costs.
const RATES: [i64; 3] = [20, 10, 10];
/// How many of each the shop lets you hold.
const CAPS: [i64; 3] = [100, 200, 500];

struct FakeShop {
    held: Mutex<[i64; 4]>,
    member: bool,
    /// The shop doesn't sell token B.
    no_b: bool,
}

impl FakeShop {
    fn inventory(&self) -> Value {
        let held = self.held.lock();
        NAMES
            .iter()
            .zip(1..)
            .zip(held.iter())
            .filter(|(_, held)| **held > 0)
            .map(|((name, id), held)| {
                json!({ "ItemID": id, "CharItemID": id, "sName": name, "iQty": held, "iStk": 1000,
                    "sType": "Item", "bCoins": 0, "bUpg": 0 })
            })
            .collect()
    }

    fn shop(&self) -> Value {
        (0..3)
            .filter(|i| !(self.no_b && *i == 1))
            .map(|i| {
                json!({ "ItemID": i + 1, "ShopItemID": i + 11, "sName": NAMES[i], "iQty": 1,
                    "iStk": CAPS[i], "sType": "Item", "bCoins": 0, "bUpg": 0, "iCost": 0,
                    "turnin": [{ "ItemID": i + 2, "sName": NAMES[i + 1], "iQty": RATES[i] }] })
            })
            .collect()
    }

    /// Pays with the next token, all or nothing.
    fn buy(&self, id: i64, quantity: i64) {
        let token = usize::try_from(id - 1).unwrap();
        let price = RATES[token] * quantity;
        let mut held = self.held.lock();
        if held[token + 1] >= price {
            held[token + 1] -= price;
            held[token] += quantity;
        }
    }
}

impl FlashHost for FakeShop {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        let number = |i: usize| match args.get(i) {
            Some(FlashArg::Number(n)) => *n as i64,
            _ => 0,
        };
        let path = match args.first() {
            Some(FlashArg::String(s)) => s.as_str(),
            _ => "",
        };
        let inventory = [("world.myAvatar.items", self.inventory().to_string())];
        Ok(match (name, path) {
            ("isLoggedIn", _) => "true".into(),
            ("isNull", _) => "false".into(),
            ("getGameObject", "world.strMapName") => "\"collection\"".into(),
            ("getGameObject", "world.shopinfo.ShopID") => "325".into(),
            ("getGameObject", "world.shopinfo.items") => self.shop().to_string(),
            ("getGameObject", "world.myAvatar.items") => inventory[0].1.clone(),
            ("getGameObject", "world.myAvatar.objData.iBagSlots") => "100".into(),
            ("getGameObject", "world.myAvatar.objData.iUpgDays") => {
                if self.member { "30" } else { "-1" }.into()
            }
            ("getGameObject", "world.myAvatar.dataLeaf.intState") => "1".into(),
            ("getGameObject", path) if path.starts_with("world.lock.") => {
                r#"{"ts":0,"cd":0}"#.into()
            }
            ("callGameFunction", "loaderInfo.applicationDomain.hasDefinition") => "false".into(),
            // The stubbed farming: up to `number(1)` of the token `number(0)`.
            ("testFarm", _) => {
                let mut held = self.held.lock();
                let token = &mut held[usize::try_from(number(0)).unwrap()];
                *token = (*token).max(number(1));
                "null".into()
            }
            ("buyItemByID", _) => {
                self.buy(number(0), number(2));
                "null".into()
            }
            ("getGameObject", path) => {
                crate::common::sub_path(path, &inventory).unwrap_or_else(|| "null".into())
            }
            _ => "null".into(),
        })
    }
}

/// `swagTokenA(quant)` from `held` (tokens A to D): the log and what is held after it.
fn run(name: &str, shop: FakeShop, quant: i64) -> (String, [i64; 4]) {
    let dir = std::env::temp_dir().join(format!("turu-test-swag-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    crate::common::data_dir();
    let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../scripts/core")
        .canonicalize()
        .unwrap();
    let source = format!(
        r#"import {{ bot }} from "turu";
import {{ Core }} from "{core}/CoreBots";
import {{ CoreFarms }} from "{core}/CoreFarms";
const stub = Core as any;
for (const name of ["join", "jumpWait", "sleep", "equipClass", "registerQuests", "cancelRegisteredQuests",
    "savedState", "addDrop"]) stub[name] = () => {{}};
stub.checkSaveState = () => false;
stub.isMember = {member}; // Set by setOptions.
stub.killMonster = (_map: string, _cell: string, _pad: string, _name: string, item: string, quant: number) =>
    bot.flash.call("testFarm", "ABCD".indexOf(item.slice(-1)), quant);
export default function main(): void {{
    new CoreFarms().swagTokenA({quant});
    console.log("done");
}}
"#,
        core = core.to_string_lossy(),
        member = shop.member,
    );
    std::fs::write(dir.join("main.ts"), source).unwrap();

    let bot = Bot::new();
    bot.options.write().action_delay = 0;
    let shop = Arc::new(shop);
    bot.set_host(Some(shop.clone()));
    bot.scripts.load(&dir.join("main.ts"));
    script::start(&bot).unwrap();
    let start = Instant::now();
    while bot.scripts.is_running() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "script didn't finish, holding {:?}: {}",
            shop.held.lock(),
            bot.logs.script.text()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let held = *shop.held.lock();
    (bot.logs.script.text(), held)
}

#[test]
fn tokens_already_held_dont_stop_the_exchange() {
    // The three stalls of the report (B worked out from what the purchase asked for), and a
    // non-member's first pass, which leaves some of B.
    let cases = [
        ("first", [0, 2, 228, 0], true),
        ("second", [0, 4, 206, 0], true),
        ("third", [0, 4, 228, 0], true),
        ("nonmember", [0, 5, 3, 0], false),
    ];
    // At once: each waits for its purchases by the clock.
    std::thread::scope(|scope| {
        for (name, held, member) in cases {
            scope.spawn(move || {
                let shop = FakeShop {
                    held: Mutex::new(held),
                    member,
                    no_b: false,
                };
                let (log, held) = run(name, shop, 2);
                assert!(log.contains("done"), "{name}: {log}");
                assert!(held[0] >= 2, "{name}: {held:?} {log}");
                assert!(!log.contains("Missing"), "{name}: {log}");
            });
        }
    });
}

#[test]
fn an_exchange_that_buys_nothing_stops_the_script() {
    let shop = FakeShop {
        held: Mutex::new([0, 2, 228, 0]),
        member: true,
        no_b: true,
    };
    let (log, held) = run("nob", shop, 2);
    assert_eq!(held, [0, 2, 228, 0]);
    assert!(log.contains("A/B/C/D stay at 0/2/228/0"), "{log}");
    assert!(!log.contains("done"), "{log}");
}
