# Stream tips: one useful sentence from a device's own streams

After a few evenings of play, Nightjar says one thing on Home and offers one button: "On this device, HEVC pictures are shown 3 ms sooner than AV1. [Switch to HEVC] [No thanks] [Why?]". It never changes a setting by itself, never shows anything during a stream and sends nothing anywhere.

The Stream Doctor ([11](https://github.com/RamazanKara/Rubylight/blob/v8.0.1/docs/designs/11-stream-doctor.md)) explains the stream that runs. This compares many streams, from the same once-a-second measurements.

## Pieces

| Piece | Where |
| --- | --- |
| One stream in numbers | `client/protocol/policy/src/advice.rs`: `Meter` turns the Stream Doctor's ticks into one `Record` of medians |
| The decision | `client/protocol/native-api/src/advice.rs` and `advice/`: pure, without clock, files or devices, shared by host and Nightjar. `Book::peek` reads, `Book::show` counts the day, `Book::answer` and `Book::undo` take the player's word |
| Desktop, iPhone, Apple TV, LG TV | `desktop-config/src/tips.rs` (`tips.json`, the PC's own setting and its undo), `desktop-ui/src/ui/home/tip.rs` (the card), `desktop-media/src/stream/tips.rs` (the measurements) |
| Android | JSON calls into `nightjar_policy::advice::call`, the same book |
| PC console | the PC's own book per device, for apps that give no tips themselves |

A `Finding` carries the change, the numbers of both sides and the expected gain. `Finding::sentence` names a template and its values, which each client translates. `Finding::in_english` is for logs and assistants. `Finding::place` stays out of both: a plain mark of a name can be guessed back.

## What is said, and when

An evening counts once, however many streams it had, because they share the game, the neighbours' Wi-Fi and the heat of the room. A pause of six hours starts a new one. Streams under five minutes and games with stream settings of their own do not count.

| Tip | Needs |
| --- | --- |
| Shown sooner: codec or pacing | 5 evenings with each value, at least 2 ms, cautiously at least 1 ms |
| Steadier: codec, pacing, frame rate, HDR | 5 evenings with each value, at least 3 % fewer seconds with missing pictures (HDR 6 %), cautiously half of that |
| The Wi-Fi router keeps leaving its channel: a fixed one in its settings may help | Seen on 4 of the last 5 evenings with any settings, not on a cable (`nightjar_policy::channel_scan`). A hint with "Got it", nothing to switch. The Stream Doctor's own finding (`Stats::channel_scan`), not a second detector. A stream whose closing message named the router already does not count, so one cause gets one hint |
| Pictures get lost: a third less bitrate | Loss in 2 % of the seconds, on 4 of the last 5 evenings. Not when a lower bitrate lost them too, nor when an automatic lowers it anyway |
| Decoder too slow: HEVC, H.264 or fewer pictures | Longer than a picture lasts and pictures missing, on 4 of the last 5 evenings |
| Device gets hot: the highest frame rate that stayed cool, else the next lower | On 4 of the last 5 evenings of 15 minutes and more |
| Room for more bitrate | 3 clean evenings, large pictures arrived much faster than needed. Two thirds of the worst evening's speed, at most double, at most 1.4 times the app's own choice, never on mobile data |

Compared are only streams of the same PC, network, screen and system version with all other settings equal (bitrates within a quarter), and within one value of the same decoder. What a player changed for one evening only, such as the bitrate in the Control Center, does not count. The gain is the middle of all differences between an evening here and one there (Hodges-Lehmann), its cautious end the bound of the Mann-Whitney test that errs once in a hundred. What was not measured supports nothing. The lower frame rate and H.264 are never suggested for their delay alone, and nothing that loses more pictures.

A tip never moves the page: one that is found while Home is open waits until Home opens again.

The most urgent tip wins: router, loss, decoder, heat, steadier, sooner, room. One on show stays until it is answered or clearly gone (60 % of the bar), so it does not come and go.

## Never back and forth

- Whatever the player answers is settled for this PC for 180 days, in both directions. Nothing leads back to a value left on advice, and no later bitrate or frame rate crosses a settled step.
- One change at a time, three quiet days after each answer.
- "No thanks" holds for good. A tip seen on three days without an answer counts as "No thanks".
- After four evenings with the change its promise is judged: 40 % of the expected gain keeps it, because a few evenings measure it only roughly. Otherwise the card says so and offers the way back. Undo is on the card until then or until "OK".
- A change writes only the PC's own setting. Undo puts the old value back, or nothing when the player has set something else since.

## Checked by simulation

`advice/tests/players.rs` plays simulated evenings: each differs by itself, one stream in twenty is odd, one evening in twenty loses pictures. The tests hold these goals; the measured figures of a run are printed by the tests.

| Question | Goal |
| --- | --- |
| Told something untrue in 90 days when nothing differs | at most 1 in 100 players |
| Told of a codec that is 3 ms sooner within 60 days, of heat, loss or room within 45 | at least 9 in 10 |
| A kept promise called missed | at most 1 in 20 |
| An empty promise noticed | at least 8 in 10 |
| Led back to a value left on advice, two years of following everything | never |

The noise is an assumption, not a measurement of real homes. Real books should replace it before the thresholds are loosened.

## Limits

- Most players use one codec, so most tips will be about loss, heat and room.
- LG TVs do not say when a picture is shown or how warm they are: only lost pictures lead to a tip there. On Windows and X11 the time ends when the picture is handed over, which is fine for a comparison on one device.
- "Room" rests on how fast large pictures arrive, and the PC's pacing limits that. It errs towards silence.

## Off

**Stream tips** in the settings turns it off and deletes the records.
