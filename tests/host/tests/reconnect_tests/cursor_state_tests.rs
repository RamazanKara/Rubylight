//! Cursor state (0x5542 version 2) for automatic mouse mode through the real RTSP server and
//! control loop: a request with `want_state` gets complete states, a change of position alone
//! once and any other change twice (unreliable and reliable) under one seq, and a cursor the PC
//! holds against the client's mouse input goes again unchanged; a version 2 request without it
//! still gets 12-byte version 1 positions. The fixture has no capture or injector, so the tests note
//! the frame and Windows' cursor as the encode loop and control pass do.
use super::*;
use butterpollo_input_policy::client_cursor::{
    CURSOR_POSITION_MESSAGE_TYPE, CURSOR_SHAPE_REQUEST_MESSAGE_TYPE, CursorPosition,
    CursorShapeRequest, CursorState, OsCursor, Pointer,
};

/// The fixture's stream size, which positions are normalized across.
const STREAM: (u32, u32) = (640, 480);
/// The control peer that owns the cursor session: the harness's one client is the host's
/// first ENet peer.
const OWNER: usize = 0;

fn request(enabled: bool, want_state: bool) -> Vec<u8> {
    CursorShapeRequest {
        enabled,
        max_edge: 127,
        want_position: enabled,
        want_state,
    }
    .encode_bytes()
}

/// Moonlight's input channel message.
const INPUT_MESSAGE_TYPE: u16 = 0x0206;

/// A relative mouse move (magic 7).
fn relative_move(dx: i16, dy: i16) -> Vec<u8> {
    let mut b = vec![0u8; 12];
    b[..4].copy_from_slice(&8u32.to_be_bytes());
    b[4..8].copy_from_slice(&7u32.to_le_bytes());
    b[8..10].copy_from_slice(&dx.to_be_bytes());
    b[10..12].copy_from_slice(&dy.to_be_bytes());
    b
}

/// An absolute mouse position (magic 5) across the stream, its reference size less one as
/// Moonlight sends it.
fn absolute_position(x: i16, y: i16) -> Vec<u8> {
    let mut b = vec![0u8; 18];
    b[..4].copy_from_slice(&14u32.to_be_bytes());
    b[4..8].copy_from_slice(&5u32.to_le_bytes());
    b[8..10].copy_from_slice(&x.to_be_bytes());
    b[10..12].copy_from_slice(&y.to_be_bytes());
    b[14..16].copy_from_slice(&(STREAM.0 as i16 - 1).to_be_bytes());
    b[16..18].copy_from_slice(&(STREAM.1 as i16 - 1).to_be_bytes());
    b
}

/// The 0x5542 payloads the client heard, in arrival order.
fn heard(client: &Client) -> Vec<Vec<u8>> {
    client
        .cursor
        .lock()
        .unwrap()
        .iter()
        .filter(|(kind, _)| *kind == CURSOR_POSITION_MESSAGE_TYPE)
        .map(|(_, payload)| payload.clone())
        .collect()
}

/// The states the client heard, each copy.
fn states(client: &Client) -> Vec<CursorState> {
    heard(client)
        .iter()
        .map(|payload| {
            assert_eq!((payload.len(), payload[0]), (20, 2), "a version 2 state");
            CursorState::decode(payload).expect("a valid state")
        })
        .collect()
}

/// The copies of the state numbered `seq` the client heard.
fn copies(client: &Client, seq: u32) -> Vec<CursorState> {
    states(client)
        .into_iter()
        .filter(|state| state.seq == seq)
        .collect()
}

/// Lets several control passes (8 ms each at most) and their loopback delivery go by.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(250)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_state_request_gets_states_and_flag_changes_both_ways_under_one_seq() -> Result<()> {
    let h = Harness::configured(10_000, 1, "capture=ddx\n").await?;
    let launch = h.launch(0, false).await?;
    let (session, client) = h.play(&launch).await?;
    client.send_encrypted(
        &launch.key,
        0,
        CURSOR_SHAPE_REQUEST_MESSAGE_TYPE,
        &request(true, true),
    );
    until("a cursor state session", WAIT, || {
        session.client_cursor.state_session()
    })
    .await;
    let arrow: Arc<[u8]> = [0, 0, 0, 255].repeat(4 * 4).into();
    let pointer = || Pointer {
        width: 4,
        height: 4,
        hotspot: [0, 0],
        logic: false,
        pixels: &arrow,
    };
    let at = |x: i32, y: i32| {
        (
            CursorPosition::normalize(x, STREAM.0),
            CursorPosition::normalize(y, STREAM.1),
        )
    };

    // The first frame: the first state goes both ways.
    session.client_cursor.note_frame(
        Some(pointer()),
        "fake",
        Some([320, 240]),
        STREAM,
        true,
        Some(std::time::Instant::now()),
    );
    until("the first state, both copies", WAIT, || {
        states(&client).len() >= 2
    })
    .await;
    let first = states(&client)[0];
    assert_eq!(
        (first.visible, first.composited, first.clip),
        (true, false, None)
    );
    assert_eq!((first.x_norm, first.y_norm), at(320, 240));
    assert_eq!(copies(&client, first.seq), [first, first]);

    // A move alone: one copy, the next seq.
    session.client_cursor.note_frame(
        Some(pointer()),
        "fake",
        Some([100, 50]),
        STREAM,
        true,
        Some(std::time::Instant::now()),
    );
    until("the move", WAIT, || states(&client).len() >= 3).await;
    settle().await;
    let moved = states(&client)[2];
    assert_eq!(moved.seq, first.seq + 1);
    assert_eq!((moved.x_norm, moved.y_norm), at(100, 50));
    assert_eq!(copies(&client, moved.seq).len(), 1, "a move goes once");

    // The capture loses separation: the cursor is in the video, and Windows (not read yet)
    // shows none. Both ways, at the last visible position.
    session.client_cursor.note_frame(
        None,
        "fake",
        None,
        STREAM,
        false,
        Some(std::time::Instant::now()),
    );
    until("the composited state, both copies", WAIT, || {
        copies(&client, moved.seq + 1).len() == 2
    })
    .await;
    let composited = copies(&client, moved.seq + 1)[0];
    assert_eq!((composited.visible, composited.composited), (false, true));
    assert_eq!((composited.x_norm, composited.y_norm), at(100, 50));

    // Windows shows its cursor there, confined to the top half: both ways, with the clip.
    let clip = Some([0, 0, 65535, 32767]);
    session.client_cursor.note_os(
        OWNER,
        OsCursor {
            showing: true,
            position: Some((1000, 2000)),
            clip,
        },
    );
    until("Windows' cursor with its clip, both copies", WAIT, || {
        copies(&client, moved.seq + 2).len() == 2
    })
    .await;
    let clipped = copies(&client, moved.seq + 2)[0];
    assert_eq!(
        (
            clipped.visible,
            clipped.composited,
            clipped.x_norm,
            clipped.y_norm,
            clipped.clip
        ),
        (true, true, 1000, 2000, clip)
    );

    // Nothing changes: nothing more is sent, and every seq came in order.
    settle().await;
    let all = states(&client);
    assert_eq!(all.len(), 7, "{all:?}");
    assert!(
        all.windows(2).all(|pair| pair[0].seq <= pair[1].seq),
        "{all:?}"
    );

    client.send_encrypted(
        &launch.key,
        1,
        CURSOR_SHAPE_REQUEST_MESSAGE_TYPE,
        &request(false, false),
    );
    until("the pointer back in the video", WAIT, || {
        !session.client_cursor.active()
    })
    .await;
    assert!(!session.client_cursor.state_session());
    h.end(&session, client).await?;
    h.finish().await
}

/// A game that keeps its visible cursor on one spot, putting it back before each frame. After
/// the client's relative input, or an absolute position the PC did not keep, a frame that still
/// shows that spot sends it again under the next seq, which the client needs to tell the cursor
/// is being re-centred. A frame that shows the client's own position sends nothing more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cursor_the_pc_holds_against_the_clients_input_goes_again() -> Result<()> {
    let h = Harness::configured(10_000, 1, "capture=ddx\n").await?;
    let launch = h.launch(0, false).await?;
    let (session, client) = h.play(&launch).await?;
    client.send_encrypted(
        &launch.key,
        0,
        CURSOR_SHAPE_REQUEST_MESSAGE_TYPE,
        &request(true, true),
    );
    until("a cursor state session", WAIT, || {
        session.client_cursor.state_session()
    })
    .await;
    let arrow: Arc<[u8]> = [0, 0, 0, 255].repeat(4 * 4).into();
    // The capture's frames: the cursor at the centre, whatever the input did.
    let frame = |captured_at: Option<std::time::Instant>| {
        session.client_cursor.note_frame(
            Some(Pointer {
                width: 4,
                height: 4,
                hotspot: [0, 0],
                logic: false,
                pixels: &arrow,
            }),
            "fake",
            Some([320, 240]),
            STREAM,
            true,
            captured_at,
        );
    };
    let initial_capture = std::time::Instant::now();
    frame(Some(initial_capture));
    until("the first state, both copies", WAIT, || {
        states(&client).len() >= 2
    })
    .await;
    settle().await;
    assert_eq!(states(&client).len(), 2, "unchanged: nothing more");
    let first = states(&client)[0];

    // Re-encoding the reused pre-input frame (`None`) or a capture acquired before injection
    // (`Some(initial_capture)`) after an absolute move must NOT resend the initial centre.
    client.send_encrypted(
        &launch.key,
        1,
        INPUT_MESSAGE_TYPE,
        &absolute_position(500, 240),
    );
    tokio::time::sleep(Duration::from_millis(40)).await;
    for _ in 0..5 {
        frame(None);
        frame(Some(initial_capture));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    settle().await;
    assert_eq!(
        states(&client).len(),
        2,
        "reused and pre-injection frames must not resend the initial centre"
    );
    // Once a genuinely post-injection capture still shows the centre, the host resends it.
    until("post-injection centre resend", WAIT, || {
        frame(Some(std::time::Instant::now()));
        states(&client).len() >= 3
    })
    .await;

    // Relative moves, then an absolute position elsewhere: the frames still show the centre.
    let inputs = [
        relative_move(5, 0),
        relative_move(5, 0),
        absolute_position(520, 240),
    ];
    for (n, input) in inputs.iter().enumerate() {
        client.send_encrypted(&launch.key, n as u32 + 2, INPUT_MESSAGE_TYPE, input);
        until("the centre again", WAIT, || {
            frame(Some(std::time::Instant::now()));
            states(&client).len() > 3 + n
        })
        .await;
    }
    // The client's own position at the centre: the frames show its echo, nothing more goes.
    client.send_encrypted(
        &launch.key,
        5,
        INPUT_MESSAGE_TYPE,
        &absolute_position(320, 240),
    );
    for _ in 0..10 {
        frame(Some(std::time::Instant::now()));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    settle().await;
    let all = states(&client);
    assert_eq!(
        all.len(),
        6,
        "one state per input the PC held against: {all:?}"
    );
    for (i, again) in all[2..].iter().enumerate() {
        assert_eq!(
            *again,
            CursorState {
                seq: first.seq + 1 + i as u32,
                ..first
            }
        );
    }
    h.end(&session, client).await?;
    h.finish().await
}

/// A version 2 request without `want_state`, as every Nightjar before automatic mouse mode
/// sends it, gets exactly the version 1 positions it got before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_position_request_still_gets_version_1_positions() -> Result<()> {
    let h = Harness::configured(10_000, 1, "capture=ddx\n").await?;
    let launch = h.launch(0, false).await?;
    let (session, client) = h.play(&launch).await?;
    client.send_encrypted(
        &launch.key,
        0,
        CURSOR_SHAPE_REQUEST_MESSAGE_TYPE,
        &request(true, false),
    );
    until("a cursor session", WAIT, || session.client_cursor.active()).await;
    assert!(!session.client_cursor.state_session());
    let arrow: Arc<[u8]> = [0, 0, 0, 255].repeat(4 * 4).into();
    let pointer = Pointer {
        width: 4,
        height: 4,
        hotspot: [0, 0],
        logic: false,
        pixels: &arrow,
    };
    session
        .client_cursor
        .note_with_position(Some(pointer), "fake", Some([320, 240]), STREAM);
    // Windows' cursor is not read for such a session, and would change nothing.
    session.client_cursor.note_os(
        OWNER,
        OsCursor {
            showing: true,
            position: Some((1, 1)),
            clip: Some([0, 0, 1, 1]),
        },
    );
    until("a position", WAIT, || !heard(&client).is_empty()).await;
    session
        .client_cursor
        .note_with_position(None, "fake", None, STREAM);
    until("the hidden position", WAIT, || heard(&client).len() >= 2).await;
    settle().await;
    let positions: Vec<CursorPosition> = heard(&client)
        .iter()
        .map(|payload| {
            assert_eq!((payload.len(), payload[0]), (12, 1), "a version 1 position");
            CursorPosition::decode(payload).expect("a valid position")
        })
        .collect();
    assert_eq!(positions.len(), 2, "{positions:?}");
    assert_eq!(
        (positions[0].visible, positions[0].x_norm),
        (true, CursorPosition::normalize(320, STREAM.0))
    );
    assert!(!positions[1].visible);
    assert_eq!(positions[1].seq, positions[0].seq + 1);
    h.end(&session, client).await?;
    h.finish().await
}
