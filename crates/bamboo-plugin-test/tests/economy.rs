//! 一家银行、一家商店：两座岛同时付款、直接问价、后台发工资，对方崩了也不受牵连，关服再开一分
//! 不差。
//!
//! A bank and a shop: two islands pay at once, ask for prices directly and pay wages in the
//! background. A crashing provider takes nobody with it, and not a coin differs after a restart.
use bamboo_plugin::{Api, Currency, PayError, Payment, Plugin, Registrar, Status, abi};
use bamboo_plugin_test::{Mode, World};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicI64, AtomicU64, Ordering::SeqCst},
};

const SHOP: abi::Uuid = abi::Uuid { high: 9, low: 9 };
/// 每人买这么多次，后面几次钱不够。 / Purchases per player, the last few unaffordable.
const ROUNDS: u64 = 60;
/// 重启以后还会再付一遍的那一单。 / The order that is paid once more after a restart.
const ORDER: u64 = 914;

mod bank {
    use super::*;
    struct Bank {
        api: Api,
        coins: OnceLock<Currency>,
    }
    impl Plugin for Bank {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.api().provide_call("bank.fee", 1, 0)?;
            Ok(Self {
                api: reg.api(),
                coins: OnceLock::new(),
            })
        }
        fn on_enable(&self) -> Status {
            let coins = Currency::open(self.api, "coins", 2).unwrap();
            coins.share_with("shop").unwrap();
            // 精度定了就不能改。 / The precision is fixed.
            let other = Currency::open(self.api, "coins", 3).err();
            assert_eq!(other, Some(PayError::NotAllowed));
            Currency::open(self.api, "gems", 0).unwrap();
            assert!(self.coins.set(coins).is_ok());
            Status::OK
        }
        /// 手续费是金额的一成。 / The fee is a tenth of the amount.
        fn on_service_call(&self, caller: &str, request: &str, _: u64) -> Result<String, Status> {
            assert_eq!(caller, "shop");
            assert_ne!(request, "crash", "on purpose");
            let coins = self.coins.get().ok_or(Status::UNAVAILABLE)?;
            let amount = coins.parse(request).map_err(|_| Status::INVALID)?;
            Ok(coins.format(amount / 10))
        }
    }
    bamboo_plugin::export_plugin!(Bank, static_when = test);
}

static PLAYERS: Mutex<Vec<abi::Uuid>> = Mutex::new(Vec::new());
static SPENT: AtomicI64 = AtomicI64::new(0);
static TURNS: AtomicU64 = AtomicU64::new(0);
static BROKE: AtomicU64 = AtomicU64::new(0);
static WAGES: AtomicI64 = AtomicI64::new(0);
static SUPPLY: AtomicI64 = AtomicI64::new(0);
static LAST: AtomicU64 = AtomicU64::new(0);

/// 发工资的任务；比它小的是还要买几次。 / The wage task; anything below counts remaining purchases.
const WAGE: u64 = 1000;

struct Shop {
    api: Api,
    coins: OnceLock<Currency>,
}
impl Shop {
    fn coins(&self) -> &Currency {
        self.coins.get().unwrap()
    }
    fn start(&self, player: u64) -> Result<(), Status> {
        let api = self.api;
        let me = api.player(player)?.uuid;
        PLAYERS.lock().unwrap().push(me);
        self.coins().deposit(me, 10_000)?;
        api.run_on_player(me, 1, ROUNDS)
    }
    fn buy(&self, player: u64, left: u64) -> Result<(), Status> {
        let (api, coins) = (self.api, self.coins());
        let me = api.player(player)?.uuid;
        let price = coins.parse("2.5").unwrap();
        let fee = api.call_service("bank.fee", 1, &coins.format(price))?;
        assert_eq!(fee, "0.25");
        let total = price + coins.parse(&fee).unwrap();
        match coins.transfer(me, SHOP, total) {
            Ok(_) => {
                SPENT.fetch_add(total, SeqCst);
            }
            Err(PayError::Insufficient { balance }) => {
                assert_eq!(balance, 10_000 % total);
                BROKE.fetch_add(1, SeqCst);
            }
            Err(other) => panic!("{other}"),
        }
        // 世界线程不许等盘。 / World threads may not wait for the disk.
        assert_eq!(coins.sync(), Err(PayError::Other(Status::NO_CONTEXT)));
        TURNS.fetch_add(1, SeqCst);
        if left > 1 {
            api.run_on_player(me, 1, left - 1)?;
        }
        Ok(())
    }
    /// 后台任务：一次发很多笔，等落盘再算数，不占岛的时间。
    /// A background task: many payments at once, counted once on disk, taking no island time.
    fn pay_wages(&self) -> Result<(), Status> {
        let coins = self.coins();
        let mut paid = 0;
        for &player in PLAYERS.lock().unwrap().iter() {
            for _ in 0..500 {
                coins.deposit(player, 3)?;
                paid += 3;
            }
        }
        coins.sync()?;
        assert_eq!(self.api.call_service("bank.fee", 1, "1")?, "0.10");
        WAGES.store(paid, SeqCst);
        Ok(())
    }
    fn check(&self) -> Result<(), Status> {
        let coins = self.coins();
        let top = coins.top(0, 10)?;
        assert!(top.is_sorted_by(|a, b| a.balance >= b.balance));
        assert_eq!(top.len() as u32, coins.accounts()?);
        let sum: i64 = top.iter().map(|row| row.balance).sum();
        assert_eq!(sum, coins.supply()?);
        SUPPLY.store(sum, SeqCst);
        Ok(())
    }
    fn order(&self) -> Result<(), Status> {
        let coins = self.coins();
        let number = coins.pay(ORDER, Payment::Withdraw(SHOP), 5)?;
        // 再付一遍还是那一笔；换个金额就不认。 / Paying again is the same payment; another amount is not.
        assert_eq!(coins.pay(ORDER, Payment::Withdraw(SHOP), 5), Ok(number));
        assert_eq!(
            coins.pay(ORDER, Payment::Withdraw(SHOP), 6),
            Err(PayError::ReferenceUsed)
        );
        // 每种付不成都说得清是哪一种。 / Every failure says which one it is.
        let deposit = |amount| coins.deposit(SHOP, amount);
        assert_eq!(deposit(i64::MAX), Err(PayError::TooMuch));
        assert_eq!(deposit(0), Err(PayError::Invalid));
        assert_eq!(coins.transfer(SHOP, SHOP, 1), Err(PayError::Invalid));
        let gems = Currency::find(self.api, "gems")?;
        assert_eq!(gems.withdraw(SHOP, 1), Err(PayError::NotAllowed));
        LAST.store(number, SeqCst);
        Ok(())
    }
    /// 银行崩了：这次没办成，自己照常；它管的钱也停了，说得出是停了。
    /// The bank crashes: this call fails and the shop goes on. Its money is down too, and says so.
    fn crash(&self) -> Result<(), Status> {
        let call = |request| self.api.call_service("bank.fee", 1, request);
        assert_eq!(call("crash"), Err(Status::UNAVAILABLE));
        assert_eq!(call("1"), Err(Status::NOT_FOUND));
        assert_eq!(self.coins().balance(SHOP), Err(PayError::Down));
        assert_eq!(self.coins().deposit(SHOP, 1), Err(PayError::Down));
        LAST.store(u64::MAX, SeqCst);
        Ok(())
    }
}
impl Plugin for Shop {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for (user, name) in ["start", "wages", "check", "order", "crash"]
            .into_iter()
            .enumerate()
        {
            reg.command(name, 0, user as u64)?;
        }
        Ok(Self {
            api: reg.api(),
            coins: OnceLock::new(),
        })
    }
    fn on_enable(&self) -> Status {
        let coins = Currency::find(self.api, "coins").unwrap();
        assert_eq!((coins.name(), coins.decimals()), ("coins", 2));
        let missing = Currency::find(self.api, "tokens").err();
        assert_eq!(missing, Some(PayError::Missing));
        assert_eq!(coins.share_with("other"), Err(PayError::NotAllowed));
        assert!(self.coins.set(coins).is_ok());
        Status::OK
    }
    fn on_command(&self, player: u64, _: &str, user: u64) -> Result<(), Status> {
        match user {
            0 => self.start(player),
            1 => self.api.run_async(WAGE),
            2 => self.check(),
            3 => self.order(),
            _ => self.crash(),
        }
    }
    fn on_task(&self, player: u64, user: u64) -> Result<(), Status> {
        match user {
            WAGE => self.pay_wages(),
            left => self.buy(player, left),
        }
    }
}
bamboo_plugin::export_plugin!(Shop, static_when = test);

/// 跑到这件事发生为止。 / Tick until it happens.
fn until(world: &mut World, what: &str, ready: impl Fn() -> bool) {
    for _ in 0..3000 {
        if ready() {
            return;
        }
        world.tick(1);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("never happened: {what}");
}

fn open(root: &std::path::Path, mode: Mode) -> World {
    let mut builder = World::builder().mode(mode);
    unsafe {
        builder.register("bank", root.join("bank"), bank::bamboo_plugin_v1);
        builder.register("shop", root.join("shop"), bamboo_plugin_v1);
    }
    builder.build().unwrap()
}

#[test]
fn money_moved_from_two_islands_survives_a_restart() {
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        PLAYERS.lock().unwrap().clear();
        SUPPLY.store(0, SeqCst);
        LAST.store(0, SeqCst);
        for counter in [&SPENT, &WAGES] {
            counter.store(0, SeqCst);
        }
        TURNS.store(0, SeqCst);
        BROKE.store(0, SeqCst);

        let root = tempfile::tempdir().unwrap();
        let mut world = open(root.path(), mode);
        let players = [world.join("Alex").unwrap(), world.join("Steve").unwrap()];
        for player in players {
            assert!(world.command(player, "start"));
        }
        if mode != Mode::Lockstep {
            let [alex, steve] = players.map(|player| world.island(player));
            assert_ne!(alex, steve);
        }
        until(&mut world, "every purchase", || {
            TURNS.load(SeqCst) == 2 * ROUNDS
        });
        // 一百块买得起 36 次，一次 2.75。 / A hundred affords 36 purchases at 2.75.
        assert_eq!(SPENT.load(SeqCst), 2 * 36 * 275);
        assert_eq!(BROKE.load(SeqCst), 2 * (ROUNDS - 36));

        assert!(world.command(players[0], "wages"));
        until(&mut world, "the wages", || WAGES.load(SeqCst) != 0);
        assert_eq!(WAGES.load(SeqCst), 3000);
        assert!(world.command(players[1], "check"));
        until(&mut world, "the audit", || SUPPLY.load(SeqCst) != 0);
        assert_eq!(SUPPLY.load(SeqCst), 2 * 10_000 + 3000);
        assert!(world.command(players[1], "order"));
        until(&mut world, "the order", || LAST.load(SeqCst) != 0);
        let order = LAST.swap(0, SeqCst);
        drop(world);

        // 关服时没有特意等盘，也一笔不少；重启后同一单再付一遍，钱不再动。
        // Nothing waited for the disk before shutdown, yet nothing is missing. After the restart the
        // same order is paid again without moving money.
        SUPPLY.store(0, SeqCst);
        let mut world = open(root.path(), mode);
        let player = world.join("Alex").unwrap();
        assert!(world.command(player, "order"));
        until(&mut world, "the order again", || LAST.load(SeqCst) != 0);
        assert_eq!(LAST.swap(0, SeqCst), order);
        assert!(world.command(player, "check"));
        until(&mut world, "the audit again", || SUPPLY.load(SeqCst) != 0);
        assert_eq!(SUPPLY.load(SeqCst), 2 * 10_000 + 3000 - 5);

        assert!(world.command(player, "crash"));
        until(&mut world, "the crash", || LAST.load(SeqCst) != 0);
        assert_eq!(LAST.load(SeqCst), u64::MAX, "the shop is still alive");
    }
}
