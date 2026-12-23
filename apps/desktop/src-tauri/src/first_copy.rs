//! 同一个服务器目录只开一份。第二次打开的那一份占不到目录，就叫已经开着的把窗口拿到前面，自己退出。
//!
//! 叫法是连本机的一个端口，对上暗号。端口和暗号写在服务器目录里、只有同一个用户读得到的文件里；上次
//! 被杀掉留下的旧文件，暗号对不上，不会叫错别的程序。
//!
//! A server directory is open once. A second copy cannot claim it, so it asks the one that is open
//! to bring its window to the front, and leaves.
//!
//! It asks over a local port with a password. Both are in a file of the server directory that only
//! this user can read. With a file left by a killed copy the password does not match, so no other
//! program is taken for ours.

use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::private_file;

const FILE: &str = "desktop-open.json";
/// 一问一答最多等这么久。 / The longest one question may take.
const PATIENCE: Duration = Duration::from_secs(2);
/// 第一份可能刚占住目录、还没写好文件，多试一会儿。
/// The first copy may have claimed the directory a moment ago, without its file yet.
const KEEP_TRYING: Duration = Duration::from_secs(3);

#[derive(Serialize, Deserialize)]
struct Address {
    port: u16,
    /// 第二份说的。 / Said by the second copy.
    knock: String,
    /// 第一份答的。 / Answered by the first.
    answer: String,
}

/// 第一份怎么回答的。 / What the first copy answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// 窗口已经拿到前面了。 / Its window is in front now.
    Shown,
    /// 正在存盘退出。 / It is saving and about to exit.
    Leaving,
}

/// 占住目录之后调用：有人来叫就运行 `called`。 / Once the directory is ours: run `called` for a knock.
pub fn listen(directory: &Path, called: impl Fn() -> Reply + Send + 'static) -> io::Result<Door> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let secret = || Uuid::new_v4().simple().to_string();
    let address = Address {
        port: listener.local_addr()?.port(),
        knock: secret(),
        answer: secret(),
    };
    let file = directory.join(FILE);
    private_file::replace(&file, &serde_json::to_vec(&address)?)?;
    thread::Builder::new()
        .name("bamboo-first-copy".to_owned())
        .spawn(move || {
            for visitor in listener.incoming().flatten() {
                let _ = answer(visitor, &address, &called);
            }
        })?;
    Ok(Door(file))
}

/// 退出时把文件拿走。 / Takes the file away on exit.
pub struct Door(PathBuf);

impl Drop for Door {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn answer(
    mut visitor: TcpStream,
    address: &Address,
    called: &impl Fn() -> Reply,
) -> io::Result<()> {
    visitor.set_read_timeout(Some(PATIENCE))?;
    visitor.set_write_timeout(Some(PATIENCE))?;
    let mut knock = vec![0; address.knock.len()];
    visitor.read_exact(&mut knock)?;
    if knock != address.knock.as_bytes() {
        return Ok(());
    }
    let reply = match called() {
        Reply::Shown => b'+',
        Reply::Leaving => b'-',
    };
    visitor.write_all(address.answer.as_bytes())?;
    visitor.write_all(&[reply])
}

/// 占不到目录时调用。没有回答就不是窗口占着的，是网页面板或者命令行。
/// Once the directory turned out to be taken. No answer means that a panel or a terminal has it.
pub fn call(directory: &Path) -> Option<Reply> {
    let start = Instant::now();
    loop {
        if let Ok(reply) = knock(&directory.join(FILE)) {
            return Some(reply);
        }
        if start.elapsed() > KEEP_TRYING {
            return None;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn knock(file: &Path) -> io::Result<Reply> {
    let address: Address = serde_json::from_slice(&std::fs::read(file)?)?;
    let port = SocketAddr::from((Ipv4Addr::LOCALHOST, address.port));
    let mut first = TcpStream::connect_timeout(&port, PATIENCE)?;
    first.set_read_timeout(Some(PATIENCE))?;
    first.write_all(address.knock.as_bytes())?;
    let mut answer = vec![0; address.answer.len() + 1];
    first.read_exact(&mut answer)?;
    match answer.strip_prefix(address.answer.as_bytes()) {
        Some(b"+") => Ok(Reply::Shown),
        Some(b"-") => Ok(Reply::Leaving),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn a_second_copy_reaches_the_first_and_nobody_else() {
        let directory = std::env::temp_dir().join(format!("first-copy-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let open = listen(&directory, move || {
            if counted.fetch_add(1, Ordering::Relaxed) == 0 {
                Reply::Shown
            } else {
                Reply::Leaving
            }
        })
        .unwrap();
        assert_eq!(call(&directory), Some(Reply::Shown));
        assert_eq!(call(&directory), Some(Reply::Leaving));

        // 不知道暗号的叫不动它。 / Without the password nothing happens.
        let file = directory.join(FILE);
        let text = std::fs::read(&file).unwrap();
        let mut address: Address = serde_json::from_slice(&text).unwrap();
        address.knock = "0".repeat(address.knock.len());
        std::fs::write(&file, serde_json::to_vec(&address).unwrap()).unwrap();
        assert!(knock(&file).is_err());
        assert_eq!(calls.load(Ordering::Relaxed), 2);

        drop(open);
        assert!(!file.exists());
        assert!(knock(&file).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
