//! One program's streams, added up without a PipeWire.
use super::*;

fn stream(inbox: Option<Arc<Inbox>>) -> Input {
    Input::new(&pw::positions(2), 2, 48_000, false, inbox).unwrap()
}

fn program(input: Input, others: Vec<Input>) -> Loopback {
    Loopback {
        input,
        others,
        mix: Vec::new(),
        limiter: Limiter::new(48_000),
        drained: None,
        process: None,
    }
}

/// Packets of a program whose streams all play at `level`.
fn play(program: &mut Loopback, level: f32, packets: usize) -> Vec<f32> {
    let (mut packet, mut heard) = (Vec::new(), Vec::new());
    for _ in 0..packets {
        for input in std::iter::once(&program.input).chain(&program.others) {
            input.inbox.process(&mut [level; 240 * 2], 2, 0);
        }
        assert!(program.read_into(240, &mut packet).unwrap());
        heard.extend_from_slice(&packet);
    }
    heard
}

#[test]
fn the_level_does_not_jump_when_one_of_two_streams_ends() {
    let mut both = program(stream(None), vec![stream(None)]);
    let sum = play(&mut both, 0.9, 20);
    assert!(sum.iter().all(|v| (v - 1.).abs() < 1e-6));

    let mut alone = program(stream(Some(both.input.inbox.clone())), Vec::new());
    assert!(alone.continue_from(&mut both));
    let mut last = 0.5;
    // Two seconds: the gain is back at unity by then.
    for sample in play(&mut alone, 0.9, 400) {
        assert!(
            (last - 1e-6..last + 0.001).contains(&sample),
            "{last} to {sample}"
        );
        last = sample;
    }
    assert_eq!(last, 0.9);

    // A quiet stream that joins later finds no old gain.
    let mut later = program(stream(Some(alone.input.inbox.clone())), vec![stream(None)]);
    assert!(later.continue_from(&mut alone));
    assert_eq!(play(&mut later, 0.125, 4), [0.25; 4 * 480]);
}
