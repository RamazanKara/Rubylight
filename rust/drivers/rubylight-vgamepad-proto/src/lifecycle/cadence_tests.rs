// Copyright (c) 2026 Chase Payne
// SPDX-License-Identifier: MIT
//
// Tests the fixed 4 ms Steam Controller report cadence, which follows jlobue10's change to
// Nonary/libvirtualgamepad driver/src/driver.cpp (fork PR jlobue10/libvirtualgamepad#53, MIT).
// Adapted for Rubylight by RamazanKara (https://github.com/RamazanKara/Rubylight).

//! Unit tests for the Steam Controller (2026) state report cadence: while the
//! keep-alive worker runs, state reports leave on its 4 ms tick only, stamped as they leave.

use super::*;
use crate::protocol::{BatteryStateRequest, TouchEvent, TouchStateRequest, button_mask};
use crate::report_pump::ReportBuffer;

const OWNER: OwnerToken = 77;
/// The slot under test.
const PAD: u32 = 0;
/// A second slot, for what must not change and for a worker another slot keeps going.
const OTHER: u32 = 1;
const RIGHT_PAD: u8 = 1;

/// A started controller that VHF has not asked for a report yet.
fn create_unread(dev: &mut DeviceState, slot: u32, profile: Profile) {
    let request = CreateControllerRequest::new(slot, profile as u16);
    let (_, generation) = dev.check_create_preflight(OWNER, &request).unwrap();
    let _ = dev
        .begin_create(OWNER, &request, generation, false)
        .unwrap();
    dev.publish_vhf(slot, 0x1000 + slot as usize);
    assert!(dev.commit_start(slot, OWNER, true));
}

fn create(dev: &mut DeviceState, slot: u32, profile: Profile) {
    create_unread(dev, slot, profile);
    // VHF has a read pending. A slot without an input state unparks nothing.
    assert_eq!(dev.on_vhf_ready_for_next_report(slot, 0), (None, false));
}

/// A device whose keep-alive worker parked for a Steam Controller that then went
/// away: no tick runs any more, so the worker stays claimed and parked.
fn parked_worker_without_a_controller() -> DeviceState {
    let mut dev = DeviceState::new();
    dev.powered = true;
    create(&mut dev, PAD, Profile::SteamController);
    let (first, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), 1_000, true)
        .unwrap();
    assert!(first.is_some() && start);
    assert!(tick(&mut dev, PAD, 5_000).is_none());
    assert!(dev.begin_destroy_checked(OWNER, PAD).unwrap().is_some());
    dev.submit_finish(PAD, true);
    dev.finish_destroy_owned(PAD, OWNER);
    assert!(dev.sc26_timer_running && dev.sc26_timer_parked);
    dev
}

fn input(slot: u32, buttons: u32) -> InputStateRequest {
    InputStateRequest {
        controller_id: slot,
        buttons,
        ..Default::default()
    }
}

fn touch(event: TouchEvent, x: u16) -> TouchStateRequest {
    TouchStateRequest {
        controller_id: PAD,
        contact_index: RIGHT_PAD,
        event_type: event as u8,
        x,
        y: 32768,
        pressure: 2000,
        ..Default::default()
    }
}

/// A powered device with a Steam Controller on [`PAD`] whose first input state, at
/// 1 ms, started the keep-alive worker and went out at once. VHF has taken that
/// report and asked for the next.
fn paced_steam_controller() -> DeviceState {
    let mut dev = DeviceState::new();
    dev.powered = true;
    create(&mut dev, PAD, Profile::SteamController);
    let (first, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), 1_000, true)
        .unwrap();
    assert!(start, "the first input state starts the worker");
    let first = first.expect("the report that starts the worker goes out at once");
    assert_eq!(first.report_id, steam_controller::INPUT_REPORT_ID);
    assert!(first.rearm_keepalive);
    assert_eq!(stamp(&wire(&dev, PAD)), 1_000);
    assert!(dev.sc26_worker_paces());
    assert!(delivered(&mut dev, PAD, 1_100).is_none());
    dev
}

/// What VHF (and the Linux backend's flush loop) does with a submitted report:
/// complete it, then ask for the next one.
fn delivered(dev: &mut DeviceState, slot: u32, now_us: u64) -> Option<PendingSubmit> {
    dev.submit_finish(slot, true);
    dev.on_vhf_ready_for_next_report(slot, now_us).0
}

/// One keep-alive tick; the report it sends for `slot`, if any.
fn tick(dev: &mut DeviceState, slot: u32, now_us: u64) -> Option<PendingSubmit> {
    let (submits, count, ..) = dev.sc26_keepalive_collect(now_us);
    submits[..count]
        .iter()
        .flatten()
        .copied()
        .find(|submit| submit.controller_id == slot)
}

/// The report handed to VHF last.
fn wire(dev: &DeviceState, slot: u32) -> ReportBuffer {
    dev.slots[slot as usize].pump.in_flight
}

fn sequence(report: &ReportBuffer) -> u8 {
    report.data[1]
}

fn buttons(report: &ReportBuffer) -> u32 {
    u32::from_le_bytes([
        report.data[2],
        report.data[3],
        report.data[4],
        report.data[5],
    ])
}

fn right_pad_touched(report: &ReportBuffer) -> bool {
    buttons(report) & steam_controller::sc26_btn::RIGHT_PAD_TOUCH != 0
}

fn right_pad_x(report: &ReportBuffer) -> i16 {
    i16::from_le_bytes([report.data[24], report.data[25]])
}

fn stamp(report: &ReportBuffer) -> u32 {
    let at = steam_controller::INPUT_TIMESTAMP_OFFSET;
    u32::from_le_bytes([
        report.data[at],
        report.data[at + 1],
        report.data[at + 2],
        report.data[at + 3],
    ])
}

#[test]
fn sc26_updates_wait_for_the_tick_while_the_worker_runs() {
    let mut dev = paced_steam_controller();

    // A touch, a move and a button press arrive from the network inside one tick
    // interval. None of them becomes a report of its own.
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Down, 40_000), 1_500)
            .unwrap()
            .is_none()
    );
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Move, 41_000), 2_000)
            .unwrap()
            .is_none()
    );
    let (pending, start) = dev
        .submit_input_state(OWNER, &input(PAD, button_mask::SOUTH), 2_500, true)
        .unwrap();
    assert!(pending.is_none());
    assert!(!start);
    // VHF asking again changes nothing, and an early wake of the worker sends nothing.
    assert_eq!(dev.on_vhf_ready_for_next_report(PAD, 2_600), (None, false));
    assert!(tick(&mut dev, PAD, 3_000).is_none());

    // The tick sends the oldest queued edge: the touch, at the place it began.
    let down = tick(&mut dev, PAD, 5_000).expect("the tick sends the touch edge");
    assert_eq!(down.report_id, steam_controller::INPUT_REPORT_ID);
    assert!(down.rearm_keepalive);
    let down = wire(&dev, PAD);
    assert!(right_pad_touched(&down));
    assert_eq!(right_pad_x(&down), 7_232);
    assert_eq!(buttons(&down) & steam_controller::sc26_btn::A, 0);
    assert_eq!(stamp(&down), 5_000);

    // The button edge behind it waits for the next tick, with the newest pad position.
    assert!(delivered(&mut dev, PAD, 5_050).is_none());
    assert!(tick(&mut dev, PAD, 9_000).is_some());
    let press = wire(&dev, PAD);
    assert_ne!(buttons(&press) & steam_controller::sc26_btn::A, 0);
    assert_eq!(right_pad_x(&press), 8_232);
    assert_eq!(stamp(&press), 9_000);

    // With no edge queued the tick sends the state as it is at the tick.
    assert!(delivered(&mut dev, PAD, 9_050).is_none());
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Move, 42_000), 10_000)
            .unwrap()
            .is_none()
    );
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Move, 43_000), 12_000)
            .unwrap()
            .is_none()
    );
    assert!(tick(&mut dev, PAD, 13_000).is_some());
    let state = wire(&dev, PAD);
    assert_eq!(right_pad_x(&state), 10_232);
    assert_eq!(stamp(&state), 13_000);

    // The wire numbers stay consecutive, like the unit's.
    assert_eq!(
        [sequence(&down), sequence(&press), sequence(&state)],
        [1, 2, 3]
    );
    assert_eq!(dev.slots[PAD as usize].pump.dropped_transitions(), 0);
}

#[test]
fn sc26_move_then_up_inside_one_tick_leave_on_consecutive_ticks_move_first() {
    let mut dev = paced_steam_controller();
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Down, 40_000), 1_200)
            .unwrap()
            .is_none()
    );
    assert!(tick(&mut dev, PAD, 5_000).is_some());
    assert!(delivered(&mut dev, PAD, 5_050).is_none());

    // The last move and the lift both arrive before the next tick.
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Move, 50_000), 6_000)
            .unwrap()
            .is_none()
    );
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Up, 0), 7_500)
            .unwrap()
            .is_none()
    );
    assert_eq!(dev.on_vhf_ready_for_next_report(PAD, 7_600), (None, false));

    // First tick: the move, still touched, at the last position before the lift.
    assert!(tick(&mut dev, PAD, 9_000).is_some());
    let moved = wire(&dev, PAD);
    assert!(right_pad_touched(&moved));
    assert_eq!(right_pad_x(&moved), 17_232);
    assert_eq!(stamp(&moved), 9_000);

    // The lift does not follow on VHF's next read: it waits for the next tick.
    assert!(delivered(&mut dev, PAD, 9_050).is_none());
    assert!(tick(&mut dev, PAD, 13_000).is_some());
    let lifted = wire(&dev, PAD);
    assert!(!right_pad_touched(&lifted));
    assert_eq!(right_pad_x(&lifted), 0);
    assert_eq!(stamp(&lifted), 13_000);
    assert_eq!(sequence(&lifted), sequence(&moved).wrapping_add(1));

    // Two reports for the two events, one tick apart, and nothing left behind them.
    assert_eq!(stamp(&lifted) - stamp(&moved), SC26_TICK_MS * 1000);
    assert!(delivered(&mut dev, PAD, 13_050).is_none());
    assert_eq!(dev.slots[PAD as usize].pump.transitions_waiting(), 0);
    assert_eq!(dev.slots[PAD as usize].pump.dropped_transitions(), 0);
}

#[test]
fn sc26_report_is_stamped_when_it_leaves_not_when_it_was_encoded() {
    // The encoder writes its clock where the lifecycle stamps.
    let mut encoded = steam_controller::Sc26State::default();
    steam_controller::sc26_tick(&mut encoded, 0x1122_3344);
    let report = steam_controller::encode_input(&input(PAD, 0), &mut encoded);
    let at = steam_controller::INPUT_TIMESTAMP_OFFSET;
    assert_eq!(report[at..at + 4], 0x1122_3344u32.to_le_bytes());

    // An edge encoded at 2 ms leaves on the tick at 5 ms with the tick's time.
    let mut dev = paced_steam_controller();
    let (pending, _) = dev
        .submit_input_state(OWNER, &input(PAD, button_mask::SOUTH), 2_000, true)
        .unwrap();
    assert!(pending.is_none());
    assert!(tick(&mut dev, PAD, 5_000).is_some());
    assert_ne!(buttons(&wire(&dev, PAD)) & steam_controller::sc26_btn::A, 0);
    assert_eq!(stamp(&wire(&dev, PAD)), 5_000);

    // Without a worker a report that waited for VHF's read is stamped at that read.
    let mut dev = DeviceState::new();
    dev.powered = true;
    create(&mut dev, PAD, Profile::SteamController);
    let (first, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), 1_000, false)
        .unwrap();
    assert!(first.is_some());
    assert!(!start);
    let (second, _) = dev
        .submit_input_state(OWNER, &input(PAD, button_mask::SOUTH), 2_000, false)
        .unwrap();
    assert!(second.is_none(), "VHF still holds the first report");
    assert!(delivered(&mut dev, PAD, 2_700).is_some());
    assert_eq!(stamp(&wire(&dev, PAD)), 2_700);
}

#[test]
fn sc26_asides_stay_immediate_and_keep_their_place_behind_a_queued_edge() {
    let mut dev = paced_steam_controller();
    let battery = BatteryStateRequest {
        controller_id: PAD,
        percent: 80,
        ..Default::default()
    };

    // A battery report and a haptic acknowledgement do not wait for the tick.
    let aside = dev
        .submit_battery_state(OWNER, &battery, 1_500)
        .unwrap()
        .expect("the battery report goes out at once");
    assert_eq!(aside.report_id, steam_controller::BATTERY_REPORT_ID);
    assert!(!aside.rearm_keepalive);
    assert!(delivered(&mut dev, PAD, 1_600).is_none());
    let pulse = [steam_controller::HAPTIC_PULSE_ID, 1, 0, 0, 0, 0, 0, 0];
    let (status, ack, _) =
        dev.on_write_report(PAD, steam_controller::HAPTIC_PULSE_ID, &pulse, 1_700);
    assert_eq!(status, DriverStatus::Success);
    assert_eq!(
        ack.expect("the acknowledgement goes out at once").report_id,
        steam_controller::HAPTIC_ACK_REPORT_ID
    );
    assert!(delivered(&mut dev, PAD, 1_800).is_none());
    // Neither moved the clock the cadence goes by.
    assert_eq!(dev.slots[PAD as usize].sc26.last_report_us, 1_000);

    // Behind a queued button edge an aside keeps its place: the edge leaves on the
    // tick, the aside on VHF's next read.
    let (pending, _) = dev
        .submit_input_state(OWNER, &input(PAD, button_mask::SOUTH), 2_000, true)
        .unwrap();
    assert!(pending.is_none());
    assert!(
        dev.submit_battery_state(OWNER, &battery, 2_100)
            .unwrap()
            .is_none()
    );
    let edge = tick(&mut dev, PAD, 5_000).expect("the tick sends the edge");
    assert_eq!(edge.report_id, steam_controller::INPUT_REPORT_ID);
    let aside = delivered(&mut dev, PAD, 5_050).expect("the aside follows");
    assert_eq!(aside.report_id, steam_controller::BATTERY_REPORT_ID);
    assert!(delivered(&mut dev, PAD, 5_100).is_none());
}

#[test]
fn sc26_tick_behind_an_aside_owes_its_state_report_to_the_next_read() {
    let mut dev = DeviceState::new();
    dev.powered = true;
    create(&mut dev, PAD, Profile::SteamController);
    // Late enough for the unit's own battery report to be due on the first tick.
    let begun = SC26_BATTERY_PERIOD_US + 1_000;
    let (first, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), begun, true)
        .unwrap();
    assert!(first.is_some() && start);
    assert!(delivered(&mut dev, PAD, begun + 100).is_none());

    let aside = tick(&mut dev, PAD, begun + 4_000).expect("the tick sends the battery report");
    assert_eq!(aside.report_id, steam_controller::BATTERY_REPORT_ID);
    assert!(dev.slots[PAD as usize].sc26_report_owed);

    // The state report does not lose its tick: VHF's next read takes it.
    let state = delivered(&mut dev, PAD, begun + 4_200).expect("the owed state report follows");
    assert_eq!(state.report_id, steam_controller::INPUT_REPORT_ID);
    assert!(state.rearm_keepalive);
    assert_eq!(u64::from(stamp(&wire(&dev, PAD))), begun + 4_200);
    assert!(!dev.slots[PAD as usize].sc26_report_owed);
    // The next one is a tick after it.
    assert_eq!(dev.sc26_next_deadline_us(begun + 4_200), 4_000);
    assert!(delivered(&mut dev, PAD, begun + 4_300).is_none());
}

#[test]
fn sc26_battery_only_tick_leaves_a_queued_edge_for_its_own_tick() {
    let mut dev = DeviceState::new();
    dev.powered = true;
    create(&mut dev, PAD, Profile::SteamController);
    let begun = SC26_BATTERY_PERIOD_US + 1_000;
    let (first, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), begun, true)
        .unwrap();
    assert!(first.is_some() && start);
    assert!(delivered(&mut dev, PAD, begun + 100).is_none());
    let (pending, _) = dev
        .submit_input_state(OWNER, &input(PAD, button_mask::SOUTH), begun + 500, true)
        .unwrap();
    assert!(pending.is_none());

    // The worker wakes early with only the battery report due. It queues behind the
    // button edge, and the edge is not sent a millisecond after the last state report.
    assert!(tick(&mut dev, PAD, begun + 1_000).is_none());
    assert_eq!(dev.slots[PAD as usize].sc26.last_battery_us, begun + 1_000);
    assert!(!dev.slots[PAD as usize].sc26_report_owed);

    // The edge leaves on its tick, the battery report on VHF's next read.
    let edge = tick(&mut dev, PAD, begun + 4_000).expect("the tick sends the edge");
    assert_eq!(edge.report_id, steam_controller::INPUT_REPORT_ID);
    assert_ne!(buttons(&wire(&dev, PAD)) & steam_controller::sc26_btn::A, 0);
    let aside = delivered(&mut dev, PAD, begun + 4_050).expect("the battery report follows");
    assert_eq!(aside.report_id, steam_controller::BATTERY_REPORT_ID);
    assert!(delivered(&mut dev, PAD, begun + 4_100).is_none());
}

#[test]
fn sc26_tick_without_a_reader_owes_a_report_only_when_one_was_due() {
    let mut dev = DeviceState::new();
    dev.powered = true;
    create(&mut dev, PAD, Profile::SteamController);
    create(&mut dev, OTHER, Profile::SteamController);
    // OTHER keeps its reader, so the worker is never parked.
    let (first, start) = dev
        .submit_input_state(OWNER, &input(OTHER, 0), 1_000, true)
        .unwrap();
    assert!(first.is_some() && start);
    assert!(delivered(&mut dev, OTHER, 1_050).is_none());
    // PAD's first report waits for the tick (the worker runs already), and VHF then
    // keeps it: PAD has no read pending from here on.
    let (first, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), 1_100, true)
        .unwrap();
    assert!(first.is_none() && !start);
    assert!(tick(&mut dev, PAD, 5_000).is_some());
    assert!(delivered(&mut dev, OTHER, 5_050).is_none());

    // A tick with no reader, right after a report, owes nothing: when the reader
    // returns, an update that arrived meanwhile still waits for its tick.
    assert!(tick(&mut dev, PAD, 6_000).is_none());
    assert!(!dev.slots[PAD as usize].sc26_report_owed);
    assert!(!dev.sc26_timer_parked);
    let (pending, _) = dev
        .submit_input_state(OWNER, &input(PAD, button_mask::SOUTH), 6_100, true)
        .unwrap();
    assert!(pending.is_none());
    assert!(delivered(&mut dev, PAD, 6_200).is_none());
    assert!(tick(&mut dev, PAD, 10_000).is_some());
    assert_eq!(stamp(&wire(&dev, PAD)), 10_000);
    assert!(delivered(&mut dev, OTHER, 10_050).is_none());

    // A tick with no reader and a report due owes it: the reader's return sends what
    // is queued at once, and the cadence resumes from that report.
    assert!(tick(&mut dev, PAD, 14_000).is_none());
    assert!(dev.slots[PAD as usize].sc26_report_owed);
    assert!(!dev.sc26_timer_parked);
    let (pending, _) = dev
        .submit_input_state(OWNER, &input(PAD, 0), 14_500, true)
        .unwrap();
    assert!(pending.is_none());
    let owed = delivered(&mut dev, PAD, 14_800).expect("the owed report goes out at once");
    assert_eq!(owed.report_id, steam_controller::INPUT_REPORT_ID);
    assert_eq!(stamp(&wire(&dev, PAD)), 14_800);
    assert_eq!(buttons(&wire(&dev, PAD)) & steam_controller::sc26_btn::A, 0);
    assert!(!dev.slots[PAD as usize].sc26_report_owed);
    let (pending, _) = dev
        .submit_input_state(OWNER, &input(PAD, button_mask::SOUTH), 15_000, true)
        .unwrap();
    assert!(pending.is_none());
    assert!(delivered(&mut dev, PAD, 15_100).is_none());
}

#[test]
fn sc26_read_that_unparks_an_early_parked_worker_leaves_the_update_to_the_tick() {
    let mut dev = DeviceState::new();
    dev.powered = true;
    create(&mut dev, PAD, Profile::SteamController);
    let (first, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), 1_000, true)
        .unwrap();
    assert!(first.is_some() && start);

    // VHF still has the first report. The worker wakes a millisecond after it, finds
    // no read pending on any Steam Controller and parks itself, with nothing owed.
    assert!(tick(&mut dev, PAD, 2_000).is_none());
    assert!(dev.sc26_timer_parked);
    assert!(!dev.slots[PAD as usize].sc26_report_owed);
    let (pending, start) = dev
        .submit_input_state(OWNER, &input(PAD, button_mask::SOUTH), 2_500, true)
        .unwrap();
    assert!(pending.is_none() && !start);

    // The read that takes the first report unparks the worker. The update does not
    // leave on it, 1.7 ms behind the first report: the driver arms the timer for this
    // call, for what is left of a tick since the wake that parked.
    dev.submit_finish(PAD, true);
    assert_eq!(dev.on_vhf_ready_for_next_report(PAD, 2_700), (None, true));
    assert!(dev.sc26_worker_paces());
    assert_eq!(dev.sc26_next_deadline_us(2_700), 3_300);
    assert!(tick(&mut dev, PAD, 6_000).is_some());
    let press = wire(&dev, PAD);
    assert_ne!(buttons(&press) & steam_controller::sc26_btn::A, 0);
    assert_eq!(stamp(&press), 6_000);
    assert!(stamp(&press) - 1_000 >= SC26_TICK_MS * 1000);
}

#[test]
fn sc26_read_that_unparks_a_worker_parked_on_a_due_tick_sends_at_once() {
    let mut dev = DeviceState::new();
    dev.powered = true;
    create(&mut dev, PAD, Profile::SteamController);
    let (first, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), 1_000, true)
        .unwrap();
    assert!(first.is_some() && start);

    // Nobody reads. The tick that was due finds no read pending, owes its report
    // and parks the worker.
    assert!(tick(&mut dev, PAD, 5_000).is_none());
    assert!(dev.sc26_timer_parked);
    assert!(dev.slots[PAD as usize].sc26_report_owed);
    let (pending, start) = dev
        .submit_input_state(OWNER, &input(PAD, button_mask::SOUTH), 5_500, true)
        .unwrap();
    assert!(pending.is_none() && !start);

    // The returning reader takes the owed report at once, a tick and more after the
    // last one, and the cadence resumes from it.
    dev.submit_finish(PAD, true);
    let (pending, unpark) = dev.on_vhf_ready_for_next_report(PAD, 9_000);
    assert!(unpark);
    assert!(pending.is_some_and(|report| report.rearm_keepalive));
    assert_ne!(buttons(&wire(&dev, PAD)) & steam_controller::sc26_btn::A, 0);
    assert_eq!(stamp(&wire(&dev, PAD)), 9_000);
    assert!(!dev.slots[PAD as usize].sc26_report_owed);
    assert!(dev.sc26_worker_paces());
    let (pending, _) = dev
        .submit_input_state(OWNER, &input(PAD, 0), 9_500, true)
        .unwrap();
    assert!(pending.is_none());
    assert!(delivered(&mut dev, PAD, 9_600).is_none());
    assert!(tick(&mut dev, PAD, 13_000).is_some());
    assert_eq!(stamp(&wire(&dev, PAD)), 13_000);
}

#[test]
fn sc26_early_wake_behind_an_owed_report_does_not_put_two_state_reports_together() {
    let mut dev = DeviceState::new();
    dev.powered = true;
    create(&mut dev, PAD, Profile::SteamController);
    let begun = SC26_BATTERY_PERIOD_US + 1_000;
    let (first, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), begun, true)
        .unwrap();
    assert!(first.is_some() && start);
    assert!(delivered(&mut dev, PAD, begun + 100).is_none());

    // The tick sends the battery report and owes its state report. The driver works
    // out its next wake here, before the submits: at once, the slot being late.
    let at = begun + 4_000;
    let (submits, count, any_active, any_ready) = dev.sc26_keepalive_collect(at);
    assert_eq!(count, 1);
    assert_eq!(
        submits[0].unwrap().report_id,
        steam_controller::BATTERY_REPORT_ID
    );
    assert!(any_active && any_ready);
    assert_eq!(dev.sc26_next_deadline_us(at), 1);

    // VHF's read behind the battery report takes the owed state report.
    let state = delivered(&mut dev, PAD, at + 50).expect("the owed state report follows");
    assert_eq!(state.report_id, steam_controller::INPUT_REPORT_ID);
    let state_sent = u64::from(stamp(&wire(&dev, PAD)));
    assert_eq!(state_sent, at + 50);

    // The wake worked out before the submits comes while VHF still has that report:
    // nothing is due, nothing is owed, no read is pending, and the worker parks.
    assert!(tick(&mut dev, PAD, at + 100).is_none());
    assert!(dev.sc26_timer_parked);
    assert!(!dev.slots[PAD as usize].sc26_report_owed);

    // A touch arrives, and then VHF's read for the state report. The touch does not
    // leave on that read, 150 us behind the state report: the read unparks the
    // worker, the driver arms the timer, and the tick sends the touch.
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Down, 40_000), at + 150)
            .unwrap()
            .is_none()
    );
    dev.submit_finish(PAD, true);
    assert_eq!(
        dev.on_vhf_ready_for_next_report(PAD, at + 200),
        (None, true)
    );
    assert!(dev.sc26_worker_paces());
    assert_eq!(dev.sc26_next_deadline_us(at + 200), 3_900);
    assert!(tick(&mut dev, PAD, at + 4_100).is_some());
    let touched = wire(&dev, PAD);
    assert!(right_pad_touched(&touched));
    let touch_sent = u64::from(stamp(&touched));
    assert_eq!(touch_sent, at + 4_100);
    assert!(touch_sent - state_sent >= u64::from(SC26_TICK_MS) * 1000);
}

#[test]
fn sc26_first_report_of_a_new_controller_is_not_stranded_behind_a_parked_worker() {
    // VHF's read is pending when the first input state arrives. It goes out at once:
    // a parked worker does not hold, since no timer is armed for a held report.
    let mut dev = parked_worker_without_a_controller();
    create(&mut dev, PAD, Profile::SteamController);
    assert!(dev.sc26_timer_parked);
    let (first, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), 9_000, true)
        .unwrap();
    assert!(!start, "the worker is still claimed");
    assert!(first.is_some_and(|report| report.rearm_keepalive));
    assert_eq!(stamp(&wire(&dev, PAD)), 9_000);

    // The first input state arrives before VHF's first read. That read unparks the
    // worker and leaves the report to the tick, which the driver arms at once: the
    // slot has not reported yet.
    let mut dev = parked_worker_without_a_controller();
    create_unread(&mut dev, PAD, Profile::SteamController);
    let (first, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), 9_000, true)
        .unwrap();
    assert!(first.is_none() && !start);
    assert_eq!(dev.on_vhf_ready_for_next_report(PAD, 9_500), (None, true));
    assert_eq!(dev.sc26_next_deadline_us(9_500), 1);
    assert!(tick(&mut dev, PAD, 9_501).is_some());
    assert_eq!(stamp(&wire(&dev, PAD)), 9_501);
    assert!(dev.sc26_worker_paces());
}

#[test]
fn sc26_input_state_behind_a_touch_edge_is_not_an_edge_of_its_own() {
    let mut dev = paced_steam_controller();
    let waiting = |dev: &DeviceState| dev.slots[PAD as usize].pump.transitions_waiting();
    let unchanged = input(PAD, 0);

    // The controller state that follows a touch or a lift differs from the one
    // before only in the pad's touch bit, which the touch report carried already.
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Down, 40_000), 1_200)
            .unwrap()
            .is_none()
    );
    assert_eq!(waiting(&dev), 1);
    assert_eq!(
        dev.submit_input_state(OWNER, &unchanged, 1_300, true),
        Ok((None, false))
    );
    assert_eq!(waiting(&dev), 1);
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Move, 41_000), 1_400)
            .unwrap()
            .is_none()
    );
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Up, 0), 1_500)
            .unwrap()
            .is_none()
    );
    assert_eq!(waiting(&dev), 3);
    assert_eq!(
        dev.submit_input_state(OWNER, &unchanged, 1_600, true),
        Ok((None, false))
    );
    assert_eq!(waiting(&dev), 3);
    // A button is still an edge.
    assert_eq!(
        dev.submit_input_state(OWNER, &input(PAD, button_mask::SOUTH), 1_700, true),
        Ok((None, false))
    );
    assert_eq!(waiting(&dev), 4);

    // Touch, last move, lift, button: four ticks, the lift on the third.
    assert!(tick(&mut dev, PAD, 5_000).is_some());
    assert!(right_pad_touched(&wire(&dev, PAD)));
    assert_eq!(right_pad_x(&wire(&dev, PAD)), 7_232);
    assert!(delivered(&mut dev, PAD, 5_050).is_none());
    assert!(tick(&mut dev, PAD, 9_000).is_some());
    assert!(right_pad_touched(&wire(&dev, PAD)));
    assert_eq!(right_pad_x(&wire(&dev, PAD)), 8_232);
    assert!(delivered(&mut dev, PAD, 9_050).is_none());
    assert!(tick(&mut dev, PAD, 13_000).is_some());
    assert!(!right_pad_touched(&wire(&dev, PAD)));
    assert_eq!(buttons(&wire(&dev, PAD)) & steam_controller::sc26_btn::A, 0);
    assert!(delivered(&mut dev, PAD, 13_050).is_none());
    assert!(tick(&mut dev, PAD, 17_000).is_some());
    assert_ne!(buttons(&wire(&dev, PAD)) & steam_controller::sc26_btn::A, 0);
    assert_eq!(waiting(&dev), 0);
    assert_eq!(dev.slots[PAD as usize].pump.dropped_transitions(), 0);
}

#[test]
fn sc26_tap_without_a_move_is_two_reports_on_consecutive_ticks() {
    let mut dev = paced_steam_controller();
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Down, 40_000), 1_200)
            .unwrap()
            .is_none()
    );
    assert!(tick(&mut dev, PAD, 5_000).is_some());
    let down = wire(&dev, PAD);
    assert!(right_pad_touched(&down));
    assert_eq!(right_pad_x(&down), 7_232);
    assert!(delivered(&mut dev, PAD, 5_050).is_none());

    // The lift comes inside the next tick interval. The tick that sent the touch
    // left no report of its own behind it, so the lift is the one report that waits.
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Up, 0), 6_000)
            .unwrap()
            .is_none()
    );
    assert_eq!(dev.slots[PAD as usize].pump.transitions_waiting(), 1);
    assert!(tick(&mut dev, PAD, 9_000).is_some());
    let up = wire(&dev, PAD);
    assert!(!right_pad_touched(&up));
    assert_eq!(stamp(&up), 9_000);
    assert_eq!(sequence(&up), sequence(&down).wrapping_add(1));

    // The tick after it repeats the state as usual.
    assert!(delivered(&mut dev, PAD, 9_050).is_none());
    assert!(tick(&mut dev, PAD, 13_000).is_some());
    assert!(!right_pad_touched(&wire(&dev, PAD)));
    assert_eq!(stamp(&wire(&dev, PAD)), 13_000);
}

#[test]
fn sc26_edge_tick_keeps_a_move_that_waits_behind_the_edge() {
    let mut dev = paced_steam_controller();
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Down, 40_000), 1_200)
            .unwrap()
            .is_none()
    );
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Move, 41_000), 2_000)
            .unwrap()
            .is_none()
    );
    assert!(tick(&mut dev, PAD, 5_000).is_some());
    assert_eq!(right_pad_x(&wire(&dev, PAD)), 7_232);
    assert!(delivered(&mut dev, PAD, 5_050).is_none());

    // The move still waits, so a lift before the next tick promotes it.
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Up, 0), 6_000)
            .unwrap()
            .is_none()
    );
    assert_eq!(dev.slots[PAD as usize].pump.transitions_waiting(), 2);
    assert!(tick(&mut dev, PAD, 9_000).is_some());
    assert!(right_pad_touched(&wire(&dev, PAD)));
    assert_eq!(right_pad_x(&wire(&dev, PAD)), 8_232);
    assert!(delivered(&mut dev, PAD, 9_050).is_none());
    assert!(tick(&mut dev, PAD, 13_000).is_some());
    assert!(!right_pad_touched(&wire(&dev, PAD)));
}

#[test]
fn sc26_without_a_running_worker_and_other_profiles_send_at_once() {
    // No timer could be made: every update is a report of its own, as before.
    let mut dev = DeviceState::new();
    dev.powered = true;
    create(&mut dev, PAD, Profile::SteamController);
    let (first, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), 1_000, false)
        .unwrap();
    assert!(first.is_some() && !start);
    assert!(!dev.sc26_worker_paces());
    assert!(delivered(&mut dev, PAD, 1_100).is_none());
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Down, 40_000), 1_500)
            .unwrap()
            .is_some()
    );
    assert!(delivered(&mut dev, PAD, 1_600).is_none());
    assert!(
        dev.submit_touch_state(OWNER, &touch(TouchEvent::Move, 41_000), 2_000)
            .unwrap()
            .is_some()
    );

    // A worker that could not be started gives the claim back; the next input state
    // claims it again and is sent at once, with what was held for the lost worker
    // in front of it.
    let mut dev = paced_steam_controller();
    let (held, _) = dev
        .submit_input_state(OWNER, &input(PAD, button_mask::SOUTH), 2_000, true)
        .unwrap();
    assert!(held.is_none());
    dev.sc26_timer_running = false;
    let (pending, start) = dev
        .submit_input_state(OWNER, &input(PAD, 0), 3_000, true)
        .unwrap();
    assert!(start);
    assert!(pending.is_some());
    assert_ne!(buttons(&wire(&dev, PAD)) & steam_controller::sc26_btn::A, 0);

    // Another profile next to a paced Steam Controller is not held.
    let mut dev = paced_steam_controller();
    create(&mut dev, OTHER, Profile::DualSense);
    assert!(dev.slots[PAD as usize].sc26_holds_state(true));
    assert!(!dev.slots[PAD as usize].sc26_holds_state(false));
    assert!(!dev.slots[OTHER as usize].sc26_holds_state(true));
    let (pending, start) = dev
        .submit_input_state(OWNER, &input(OTHER, 0), 2_000, true)
        .unwrap();
    assert!(pending.is_some() && !start);
    assert!(delivered(&mut dev, OTHER, 2_100).is_none());
    let (pending, _) = dev
        .submit_input_state(OWNER, &input(OTHER, button_mask::SOUTH), 2_200, true)
        .unwrap();
    assert!(pending.is_some());
}
