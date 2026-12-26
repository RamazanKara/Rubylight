//! A mode the client asked for counts once an encoder returned a picture of it. Until then the
//! stream can go back to the mode that worked.

use super::*;
use butterpollo_media_policy::{reconfigure::Mode, stream_policy::encoder_stall_limit};

const fn mode(fps: u32) -> Mode {
    Mode {
        width: 1920,
        height: 1080,
        fps_millihz: fps * 1000,
    }
}

/// How an encoder that took its first picture stops.
#[derive(Clone, Copy, Debug)]
enum Stop {
    /// The driver's output query fails.
    Fails,
    /// Nothing comes out, and nothing fails.
    Silent,
}

/// An encoder is made and takes a picture, whose output comes later.
fn takes_a_picture(stream: &mut Stream, now: Instant) -> Result<()> {
    stream.encoder = Some(MockEncoder::default());
    stream.recovery.recreated(&stream.session);
    assert!(stream.recovery.output(vec![], || now)?.is_empty());
    assert!(stream.recovery.switched().is_none(), "taken is not shown");
    Ok(())
}

/// The encoder stops as `stop`. Returns when it was dropped.
fn stops(stream: &mut Stream, stop: Stop, now: Instant) -> Result<Instant> {
    let Stream {
        recovery, encoder, ..
    } = stream;
    let mut at = now;
    match stop {
        Stop::Fails => {
            encoder.as_mut().unwrap().poll_failure = true;
            recovery.collect(encoder, &Default::default(), || at)?;
        }
        Stop::Silent => {
            recovery.poll_full(encoder, &Default::default(), || at)?;
            at += encoder_stall_limit(recovery.recreations);
            recovery.poll_full(encoder, &Default::default(), || at)?;
        }
    }
    assert!(encoder.is_none(), "{stop:?}");
    Ok(at)
}

#[test]
fn a_mode_no_encoder_returns_a_picture_of_goes_back_to_the_one_that_worked() -> Result<()> {
    for stop in [Stop::Fails, Stop::Silent] {
        let mut stream = Stream::new()?;
        let start = Instant::now();
        let mut now = start;
        stream.recovery.switch(mode(60), start);
        for _ in 0..3 {
            assert!(stream.recovery.switch_failed().is_none(), "{stop:?}");
            takes_a_picture(&mut stream, now)?;
            now = stops(&mut stream, stop, now)?;
        }
        let (back, error) = stream.recovery.switch_failed().expect("three encoders");
        assert_eq!(back, mode(60), "{stop:?}");
        assert!(!error.to_string().is_empty());
        assert!(!stream.recovery.switching());
        // Long before a stream that only makes the same encoder again gives up.
        assert!(now - start < ENCODER_RECOVERY / 5, "{:?}", now - start);

        // The mode that worked goes on, and its first picture reports no switch.
        takes_a_picture(&mut stream, now)?;
        stream.recovery.output(vec![frame(true)], || now)?;
        assert!(stream.recovery.failing.is_none());
        assert!(stream.recovery.switched().is_none());
    }
    Ok(())
}

/// A game that fills the card makes an encoder miss its limit at any mode.
#[test]
fn a_mode_whose_third_encoder_returns_a_picture_stays() -> Result<()> {
    let mut stream = Stream::new()?;
    let start = Instant::now();
    stream.recovery.switch(mode(60), start);
    takes_a_picture(&mut stream, start)?;
    let now = stops(&mut stream, Stop::Silent, start)?;
    takes_a_picture(&mut stream, now)?;
    let now = stops(&mut stream, Stop::Fails, now)?;
    takes_a_picture(&mut stream, now)?;
    stream.recovery.output(vec![frame(false)], || now)?;
    assert!(stream.recovery.switched().is_none());
    stream.recovery.output(vec![frame(true)], || now)?;
    assert_eq!(stream.recovery.switched(), Some((mode(60), start)));
    assert!(stream.recovery.switched().is_none(), "told once");
    // What stops later is no fault of the switch.
    stops(&mut stream, Stop::Fails, now)?;
    assert!(stream.recovery.switch_failed().is_none());
    Ok(())
}

#[test]
fn the_encoder_before_a_switch_says_nothing_about_the_new_mode() -> Result<()> {
    let mut stream = Stream::new()?;
    let now = Instant::now();
    stream.recovery.switch(mode(60), now);
    // Its last picture comes out, and then it fails.
    stream.recovery.output(vec![frame(false)], || now)?;
    assert!(stream.recovery.switched().is_none());
    stops(&mut stream, Stop::Fails, now)?;
    for _ in 0..2 {
        takes_a_picture(&mut stream, now)?;
        stops(&mut stream, Stop::Fails, now)?;
        assert!(stream.recovery.switch_failed().is_none());
    }
    Ok(())
}

/// Asked for 90 and then 120 fps before a picture at 90 came out: 60 is what worked.
#[test]
fn a_second_switch_before_a_picture_keeps_the_mode_that_worked() -> Result<()> {
    let mut stream = Stream::new()?;
    let start = Instant::now();
    stream.recovery.switch(mode(60), start);
    for _ in 0..2 {
        takes_a_picture(&mut stream, start)?;
        stops(&mut stream, Stop::Fails, start)?;
    }
    stream
        .recovery
        .switch(mode(90), start + Duration::from_millis(50));
    // The new mode has all its encoders before it.
    takes_a_picture(&mut stream, start)?;
    stops(&mut stream, Stop::Fails, start)?;
    assert!(stream.recovery.switch_failed().is_none());
    assert_eq!(stream.recovery.switch_refused(), Some(mode(60)));
    assert!(!stream.recovery.switching());
    Ok(())
}

/// A lost device is no fault of the mode, however often it happens.
#[test]
fn a_lost_device_does_not_count_against_the_mode() -> Result<()> {
    let mut stream = Stream::new()?;
    let now = Instant::now();
    stream.recovery.switch(mode(60), now);
    for _ in 0..4 {
        takes_a_picture(&mut stream, now)?;
        let encoder = stream.encoder.as_mut().unwrap();
        encoder.poll_failure = true;
        encoder.removed = Some(DeviceLost(0x887a0005_u32 as i32));
        let Stream {
            recovery, encoder, ..
        } = &mut stream;
        recovery.collect(encoder, &Default::default(), || now)?;
        assert!(recovery.take_device_loss().is_some());
        assert!(recovery.switch_failed().is_none());
    }
    assert!(stream.recovery.switching());
    Ok(())
}
