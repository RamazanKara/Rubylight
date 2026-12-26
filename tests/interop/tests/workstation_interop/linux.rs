//! Nightjar against the disposable Linux host launched by tests/linux/work.sh.
use super::*;
use nightjar_core::http::{ClientIdentity, PairResult};
use std::{fs, path::Path};

/// What Work itself has used in this private namespace, in ticks: the host, its worker, the X
/// server and the window manager, without this client, the terminal and what runs in it.
fn work_processor_time() -> u64 {
    fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name() != std::process::id().to_string().as_str())
        .filter_map(|entry| fs::read_to_string(entry.path().join("stat")).ok())
        .filter(|stat| !["(xterm)", "(yes)"].iter().any(|name| stat.contains(name)))
        .filter_map(|stat| {
            let mut fields = stat.rsplit_once(')')?.1.split(' ').skip(12);
            Some(fields.next()?.parse::<u64>().ok()? + fields.next()?.parse::<u64>().ok()?)
        })
        .sum()
}

#[tokio::test]
#[ignore = "requires tests/linux/work.sh and its private login"]
async fn desktop() -> Result<()> {
    let work = Path::new("/work/probe");
    let run: Value = serde_json::from_slice(&fs::read(work.join("run-manifest.json"))?)?;
    assert_eq!(run["isolated"], true);
    assert_eq!(run["host_exe"], "/test-host");
    assert_eq!(run["ports"]["http"], 48523);
    let pin = std::env::var("RL_WORK_PIN")?;
    let client = HostClient::new("127.0.0.1", 48523, Arc::new(ClientIdentity::generate()?))?;
    let info = client.server_info_http(true)?;
    assert!(matches!(
        client.pair(&info, &pin)?,
        PairResult::Paired { .. }
    ));
    let mut permission = String::new();
    std::io::stdin().read_line(&mut permission)?;
    assert_eq!(permission, "granted\n");

    let SessionReply::Ticket { ticket, .. } =
        Work::request(&client, 1, SessionAction::Start {}, None)
    else {
        anyhow::bail!("Work refused to start");
    };
    assert_eq!(ticket.scope, "desktop");
    let mut id = 1;
    let mut apps = |operation| {
        id += 1;
        client.workstation_apps(&api::AppsRequest {
            generation: ticket.generation,
            attachment: ticket.attachment_token.clone(),
            request_id: id,
            operation,
        })
    };
    apps(api::AppsOperation::Launch { app_id: 1 })?;
    until("xterm is mapped", Duration::from_secs(5), || {
        apps(api::AppsOperation::List {}).unwrap().apps[0]
            .presentation
            .is_some()
    })
    .await;

    // The height and the pictures a second, and for height 0 the device's screen.
    let picture: Vec<u32> = std::env::var("RL_WORK_PICTURE")?
        .split(' ')
        .map(str::parse)
        .collect::<Result<_, _>>()?;
    let live = Connection::dial(&ticket, &config(&client, &ticket))?;
    let follows = client.workstation_status()?.capabilities.match_screen;
    assert_eq!(follows, picture[0] == 0);
    let wanted = if follows {
        // As Nightjar does when it takes control.
        let screen = (picture[2], picture[3]);
        id += 1;
        client.workstation_displays(&api::DisplaysRequest {
            generation: ticket.generation,
            attachment: ticket.attachment_token.clone(),
            request_id: id,
            operation: api::DisplaysOperation::MatchClient {
                preferred: api::ClientDisplay {
                    width: screen.0,
                    height: screen.1,
                    refresh_millihz: 60_000,
                    hdr: false,
                },
            },
        })?;
        screen
    } else {
        (picture[0] / 9 * 16, picture[0])
    };
    let mut desktop = Windows::<1>::shown_on(live).await;
    let route = desktop.bind_input(0).await;
    // Type "touch XYZa" in xterm: X with Shift, Y with Caps Lock, Z with the right Shift after the
    // left one came up. Only the private desktop has this working directory.
    let taps = |keys: &[u32]| -> Vec<_> {
        (keys.iter())
            .flat_map(|key| [(*key, true), (*key, false)])
            .collect()
    };
    let mut keys = taps(&[23, 18, 24, 6, 11, 44]);
    keys.push((225, true));
    keys.extend(taps(&[27]));
    keys.push((225, false));
    keys.extend(taps(&[57, 28, 57]));
    keys.extend([(225, true), (229, true), (225, false)]);
    keys.extend(taps(&[29]));
    keys.push((229, false));
    keys.extend(taps(&[4, 40]));
    for (key, down) in keys {
        let live = &mut desktop.live;
        let event = live.windows.queue_key(key, down).unwrap();
        live.channels
            .dispatch(&mut live.windows, &route, event)
            .unwrap();
    }
    let marker = work.join("config/Work Documents/XYZa");
    until("the command arrived", Duration::from_secs(5), || {
        desktop.event();
        marker.is_file()
    })
    .await;

    // The desktop opened at the chosen size, and a window that changes all the time is sent more
    // often than 30 times a second.
    let size = desktop.live.windows.snapshot().unwrap().surfaces[0].bounds;
    println!("the desktop is {size:?}, asked for {picture:?}");
    assert_eq!((size.width, size.height), wanted);
    // One letter at a time: from the key to the picture that arrives with it.
    let mut delays = vec![];
    for _ in 0..30 {
        // A cursor or a late picture must not count for the next letter.
        let mut quiet = std::time::Instant::now();
        let mut seen = desktop.frames[0];
        while quiet.elapsed() < Duration::from_millis(80) {
            desktop.event();
            if desktop.frames[0] != seen {
                (seen, quiet) = (desktop.frames[0], std::time::Instant::now());
            }
            tokio::time::sleep(Duration::from_micros(500)).await;
        }
        let pressed = std::time::Instant::now();
        for down in [true, false] {
            let live = &mut desktop.live;
            let event = live.windows.queue_key(4, down).unwrap();
            live.channels
                .dispatch(&mut live.windows, &route, event)
                .unwrap();
        }
        while desktop.frames[0] == seen && pressed.elapsed() < Duration::from_secs(2) {
            desktop.event();
            tokio::time::sleep(Duration::from_micros(500)).await;
        }
        delays.push(pressed.elapsed());
    }
    delays.sort();
    println!(
        "from a key to its picture: median {:?}, longest {:?}",
        delays[delays.len() / 2],
        delays[delays.len() - 1]
    );
    // Empty the line, then type "timeout 8 yes".
    for (key, down) in [(224, true), (24, true), (24, false), (224, false)] {
        let live = &mut desktop.live;
        let event = live.windows.queue_key(key, down).unwrap();
        live.channels
            .dispatch(&mut live.windows, &route, event)
            .unwrap();
    }
    for key in [23, 12, 16, 8, 18, 24, 23, 44, 37, 44, 28, 8, 22, 40] {
        for down in [true, false] {
            let live = &mut desktop.live;
            let event = live.windows.queue_key(key, down).unwrap();
            live.channels
                .dispatch(&mut live.windows, &route, event)
                .unwrap();
        }
    }
    let started = std::time::Instant::now();
    let load_before = work_processor_time();
    let (mut arrived, mut seen) = (vec![], desktop.frames[0]);
    while started.elapsed() < Duration::from_secs(6) {
        desktop.event();
        let now = started.elapsed();
        if desktop.frames[0] != seen && now > Duration::from_secs(1) {
            arrived.push(now);
        }
        seen = desktop.frames[0];
        tokio::time::sleep(Duration::from_micros(500)).await;
    }
    assert!(arrived.len() > 1, "the desktop stands still");
    let mut gaps: Vec<_> = arrived.windows(2).map(|two| two[1] - two[0]).collect();
    gaps.sort();
    let rate = arrived.len() as f64 / 5.;
    let gap = |part: usize| gaps[(gaps.len() * part / 100).min(gaps.len() - 1)];
    // The kernel counts 100 ticks a second, so this is percent of one core.
    let load = (work_processor_time() - load_before) as f64 / started.elapsed().as_secs_f64();
    println!("Work takes {load:.0} % of one core");
    println!(
        "{rate:.1} pictures a second, gaps: median {:?}, p95 {:?}, p99 {:?}, longest {:?}",
        gap(50),
        gap(95),
        gap(99),
        gap(100)
    );
    if picture[1] > 30 {
        assert!(rate > 33., "{rate}");
    }

    // Nobody uses the disposable desktop, so after ten seconds a lock is its own. It ends no
    // visit, and a device that left can come back while the PC is locked.
    let mut goes_on = async |seconds| {
        let end = std::time::Instant::now() + Duration::from_secs(seconds);
        until("time passes", Duration::from_secs(seconds + 5), || {
            desktop.event();
            std::time::Instant::now() > end
        })
        .await
    };
    goes_on(10).await;
    let lock = "call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Session SetLockedHint b true";
    let lock = std::process::Command::new("busctl")
        .args(lock.split(' '))
        .status()?;
    assert!(lock.success());
    goes_on(1).await;
    assert_eq!(client.workstation_status()?.phase, WorkPhase::Active);
    Work::request(&client, id + 1, SessionAction::Disconnect {}, Some(&ticket));
    let SessionReply::Ticket { ticket, .. } =
        Work::request(&client, id + 2, SessionAction::Resume {}, None)
    else {
        anyhow::bail!("the lock keeps the device out of Work");
    };
    let live = Connection::dial(&ticket, &config(&client, &ticket))?;
    let _desktop = Windows::<1>::shown_on(live).await;
    Work::request(
        &client,
        id + 3,
        SessionAction::End { confirm_end: true },
        Some(&ticket),
    );
    until("closed", Duration::from_secs(10), || {
        let status = client.workstation_status().unwrap();
        status.phase == WorkPhase::Ended && !status.ending
    })
    .await;
    let journal = fs::read(work.join("config/workstation-recovery-v2.json"))?;
    assert_eq!(
        serde_json::from_slice::<Value>(&journal)?["pending"],
        json!([])
    );
    Ok(())
}
