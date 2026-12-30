//! The rewritten connection to a real iPhone's notifications, and whether it offers its player beside our keyboard, mice
//! and notifications. ONLY WITH THE USER'S PERMISSION: both learn which apps have notifications or play. They print
//! numbers and states, neither names nor texts, press nothing and send no command. With the observer stopped and one
//! phone paired, or `IPHONE_MCP_BOND` naming the Bluetooth LE device id of one:
//! `cargo test -p bt --test phone notifications -- --ignored --nocapture`, and for the player, with
//! `IPHONE_MCP_PLAYER` the app that should be playing, the same with `player`.

use std::time::{Duration, Instant};

use bt::inbox::{AncsInbox, Options};
use phone::Messages;
use proto::Tri;

fn bond() -> String {
    std::env::var("IPHONE_MCP_BOND").unwrap_or_else(|_| match &bt::links::Links::open().all()[..] {
        [one] => one.device_id.clone(),
        v => panic!("{} phones are paired: name one with IPHONE_MCP_BOND", v.len()),
    })
}

/// Two connections, the second as after a restart.
#[test]
#[ignore = "needs a phone and the user's permission: see the top of this file"]
fn notifications_connect_and_reconnect() {
    let mut counts = Vec::new();
    for round in 1..=2 {
        let t = Instant::now();
        let b = AncsInbox::start(&bond(), |e| println!("{e:?}"));
        while b.calling().is_none() && b.state() != Tri::Off {
            assert!(t.elapsed() < Duration::from_secs(60), "not connected: {:?}", b.state());
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("round {round}: sharing {:?} after {:.1} s", b.state(), t.elapsed().as_secs_f32());
        assert_eq!(b.state(), Tri::On, "Share System Notifications is off");
        let o = b.overview().unwrap();
        println!("{} apps, {} notifications, complete {}, after {:.1} s", o.apps.len(), o.apps.iter().map(|a| a.count).sum::<usize>(), o.complete, t.elapsed().as_secs_f32());
        assert!(o.complete);
        counts.push(o.apps.len());
    }
    println!("the same number of apps both times: {}", counts[0] == counts[1]);
}

#[test]
#[ignore = "needs a phone and the user's permission: see the top of this file"]
fn the_player_is_there() {
    let ours = std::env::var("IPHONE_MCP_PLAYER").expect("IPHONE_MCP_PLAYER");
    let b = AncsInbox::start_with(&bond(), Options { media: true }, |e| println!("{e:?}"));
    let end = Instant::now() + Duration::from_secs(60);
    let found = loop {
        match b.playing(&|| false) {
            Ok(p) => break p,
            Err(e) if Instant::now() < end => println!("not yet: {}", e.detail),
            Err(e) => panic!("no: {}", e.detail),
        }
        std::thread::sleep(Duration::from_secs(1));
    };
    let is = found.player.as_deref().map(|p| p.eq_ignore_ascii_case(&ours));
    println!("player: {}", match is { None => "none", Some(true) => "ours", Some(false) => "another" });
    println!("state known: {}, volume known: {}, notifications: {:?}", found.state.is_some(), found.volume.is_some(), b.state());
    assert_eq!(is, Some(true), "nothing was sent");
}
