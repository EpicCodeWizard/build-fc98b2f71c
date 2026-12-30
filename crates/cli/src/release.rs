//! `iphone-mcp release`: gives the iPhone back to iTunes and Apple Devices, for people without an
//! agent. An agent does it with the `device` tool.

use std::time::Duration;

use pipe::client::ConnectError;
use pipe::{Connection, Hello};

/// Said before the phone goes back. What Windows does with it is the user's own setting.
pub const NETWORK: &str = "On Apple's driver the iPhone is also a network adapter, so Windows may then use its internet connection. That is a Windows setting: iphone-mcp doesn't change it.";

/// Ends the background process, if there is one. What it does may take a few seconds more. The highest build, so any observer
/// gives way.
pub fn stop_observer(name: &str) -> Result<(), String> {
    crate::takeover::end_it_now()?;
    let hello = Hello { client: format!("iphone-mcp {name}"), build: u64::MAX };
    match Connection::open(&pipe::observer_pipe()?, &hello) {
        Err(ConnectError::Missing) => Ok(()),
        // a command of the user's, and it holds the phone: nothing else can give that back
        Err(ConnectError::Stuck(pid)) => pipe::win::end_process(pid),
        Err(ConnectError::Other(e)) => Err(e),
        Ok(c) => {
            if c.end(pipe::client::FINISH, Duration::from_secs(180)) {
                Ok(())
            } else {
                Err("the background process is still busy: run `iphone-mcp stop`, then try again".into())
            }
        }
    }
}

pub fn run() -> i32 {
    let mut ours = setup::driver::phones_on_ours();
    ours.extend(setup::driver::phones_half_switched());
    if ours.is_empty() {
        println!("No iPhone is on iphone-mcp's driver: there is nothing to give back.");
        return 0;
    }
    println!("{NETWORK}");
    if let Err(e) = stop_observer("release") {
        eprintln!("Not done: {e}");
        return 1;
    }
    println!("Windows will ask for permission: the driver switch needs it.");
    let helper = setup::elevated::Helper::new();
    let mut bad = false;
    for phone in ours {
        match helper.release(&phone) {
            Ok(m) => println!("{m}"),
            Err(e) => {
                bad = true;
                eprintln!("{}{}", e.detail, e.user_action.map(|u| format!(" {u}")).unwrap_or_default());
            }
        }
    }
    bad as i32
}
