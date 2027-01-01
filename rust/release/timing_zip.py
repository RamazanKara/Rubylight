"""Read a bounded timing archive in memory. Only the two network estimates cross clocks."""
import bisect
import json
import re
import statistics
import zipfile
from collections import defaultdict

PICTURE_BYTES = 15 << 18
MEMBERS = {'host.csv': (57600, PICTURE_BYTES), 'device.csv': (57600, PICTURE_BYTES),
           'clock.csv': (480, 512 << 10), 'seconds.csv': (242, 512 << 10), 'manifest.json': (1, 8192)}
HOST_STAGES = dict(game_us='game present', present_us='capture', acquired_us='acquire', published_us='publish',
              claimed_us='claim', submitted_us='encoder submission', encoded_us='encoding',
              first_sent_us='first send', last_sent_us='last send')
DEVICE_STAGES = dict(first_packet_us='first packet',
              assembled_us='assembly', decoder_in_us='decoder input', decoder_out_us='decode',
              release_us='release', handoff_us='handoff', render_us='render callback')
STAGES = {**HOST_STAGES, **DEVICE_STAGES}


def unique(pairs):
    if len(dict(pairs)) != len(pairs):
        raise ValueError('duplicate manifest key')
    return dict(pairs)


def parse_csv(name, data):
    if not data.endswith(b'\n') or data.count(b'\n') > MEMBERS[name][0] + 1:
        raise ValueError('truncated table or too many rows')
    header, *lines = data[:-1].decode('ascii').split('\n')
    fields = header.split(',')
    if len(set(fields)) != len(fields) or len(fields) > 128 or not re.fullmatch('[a-z0-9_,]+', header):
        raise ValueError('invalid column names')
    required = {'clock.csv': {'at_us', 'offset_us', 'rtt_us', 'age_us', 'uncertainty_us'},
                'seconds.csv': {'at_us', 'side'}}.get(name, {'picture', 'outcome'}) | {'segment'}
    if not required.issubset(fields):
        raise ValueError('missing columns')
    for line in lines:
        if len(line) > 4096 or not re.fullmatch(r'-?[0-9]{0,10}(,-?[0-9]{0,10})*', line):
            raise ValueError('invalid timing row')
        row = {k: int(v) for k, v in zip(fields, line.split(','), strict=True) if v}
        if (not required.issubset(row) or not 0 <= row['segment'] <= 65535
                or not 0 <= row.get('picture', 0) <= 0xffffffff or row.get('side', 0) not in (0, 1)
                or not 1 <= row.get('outcome', 1) <= (3 if name == 'host.csv' else 5)
                or any(not -1800000000 <= value <= 0xffffffff for value in row.values())
                or any(row.get(k, 0) < 0 for k in ('rtt_us', 'age_us', 'uncertainty_us', 'missing', 'repaired',
                                                         'rate_mhz', 'refresh_mhz', 'requested_rate_mhz'))):
            raise ValueError('invalid timing value')
        yield row


def load(path):
    if path.stat().st_size > 8 << 20:
        raise ValueError('oversized timing ZIP')
    with zipfile.ZipFile(path) as archive:
        names = archive.namelist()
        if (len(set(names)) != len(names) or not set(names) <= MEMBERS.keys() or archive.comment
                or 'manifest.json' not in names or not {'device.csv', 'host.csv'}.intersection(names)):
            raise ValueError('unexpected or missing timing ZIP members')
        tables = {}
        for info in archive.infolist():
            name = info.filename
            if (info.orig_filename != name or info.extra or info.comment or info.flag_bits & 1
                    or info.compress_type != zipfile.ZIP_STORED or info.file_size != info.compress_size
                    or info.file_size > MEMBERS[name][1]):
                raise ValueError('invalid timing ZIP member')
            data = archive.read(info)
            if name == 'manifest.json':
                manifest = json.loads(data, object_pairs_hook=unique)
                if (not isinstance(manifest, dict) or manifest.get('major') != 1
                        or any(type(v) is not int or v < 0 or v > 0xffffffff for v in manifest.values())):
                    raise ValueError('unsupported timing manifest')
            else:
                tables[name] = list(parse_csv(name, data))
    for side in ('host', 'device'):
        n = len(tables.get(side + '.csv', []))
        if manifest.get(side + '_rows', n) != n:
            raise ValueError('incomplete picture table')
    for name in ('seconds.csv', 'clock.csv'):
        seen = set()
        for row in tables.get(name, []):
            key = row.get('side'), row['segment'], row['at_us']
            if key in seen:
                raise ValueError('duplicate sample')
            seen.add(key)
    return manifest, tables


def analyze(segment, hosts, devices, seconds, clocks, complete, summarize):
    clocks.sort(key=lambda c: c['at_us'])
    times = [c['at_us'] for c in clocks]
    intervals, events, bounds = defaultdict(list), [], []
    network_first, network_last, losses = [], [], []
    keys = sorted(hosts.keys() | devices.keys())
    previous, stamps = None, {}
    pairs = absent = unassembled = dropped = skipped = repaired = overlap = 0
    for n in keys:
        h, d = hosts.get(n, {}), devices.get(n, {})
        sent = h.get('outcome') == 1 and 'last_sent_us' in h
        pairs += int(bool(h and d))
        absent += int(sent and not d)
        skipped += int(h.get('outcome') == 2 or d.get('outcome') == 5)
        dropped += int(d.get('outcome') == 2)
        repaired += int(d.get('repaired', 0) > 0)
        overlap += int('first_sent_us' in h and 'encoded_us' in h and h['encoded_us'] > h['first_sent_us'])
        if sent and complete and d.get('outcome') == 2 and 'assembled_us' not in d and d.get('missing', 0):
            unassembled += 1
            losses.append(dict(picture=n, reason='was sent but never assembled', at_us=h['last_sent_us']))
        elif d.get('outcome') == 2:
            checkpoint = next((name for k, name in reversed(DEVICE_STAGES.items()) if k in d), None)
            reason = 'was dropped by the device' + (f' after {checkpoint}' if checkpoint else '')
            losses.append(dict(picture=n, reason=reason, at_us=d.get('first_packet_us')))
        elif h.get('outcome') == 3:
            losses.append(dict(picture=n, reason='was abandoned by the PC', at_us=h.get('first_sent_us')))
        for start, end, delays in [('first_sent_us', 'first_packet_us', network_first),
                                   ('last_sent_us', 'assembled_us', network_last)]:
            if not sent or start not in h or end not in d:
                continue
            at = d[end]
            i = bisect.bisect_right(times, at) - 1
            if i >= 0:
                c = clocks[i]
                age = c['age_us'] + at - times[i]
                if age <= 8_000_000 and max(c['rtt_us'], c['uncertainty_us']) <= 1_000_000:
                    delays.append(at - c['offset_us'] - h[start])
                    # 50 us/s drift in addition to the estimator's bound.
                    bounds.append(max(c['rtt_us'] / 2, c['uncertainty_us']) + age / 20000)
        current = {k: h[k] for k in HOST_STAGES if k in h}
        current.update({k: d[k] for k in DEVICE_STAGES if k in d})
        if h.get('outcome') in (2, 3) or d.get('outcome') == 5:
            current.clear()
        if d.get('outcome') != 1:
            current.pop('render_us', None)
        if previous == n - 1:
            if 'render_us' in current and 'render_us' in stamps and current['render_us'] < stamps['render_us']:
                current.pop('render_us', None)
            gaps = {k: v - stamps[k] for k, v in current.items() if k in stamps and v >= stamps[k]}
            for k, v in gaps.items():
                intervals[k].append(v)
            if gaps:
                events.append((n, current, gaps))
        previous, stamps = n, current
    shown = intervals.get('render_us', [])
    shown_median = statistics.median(shown) if shown else None
    observed = shown or intervals.get('last_sent_us') or intervals.get('assembled_us')
    rates = [s['rate_mhz'] for s in seconds if s.get('rate_mhz', 0) > 0]
    period = statistics.median(observed) if observed else None
    if rates and not any(s.get('vrr') for s in seconds):
        period = 1e9 / statistics.median(rates)
    hitches = []
    for n, current, gaps in events:
        first = next((k for k, v in gaps.items() if period and v > period * 1.5), None)
        if first:
            hitches.append(dict(picture=n, at_us=current[first], first=first, intervals_us=gaps,
                                repaired=devices.get(n, {}).get('repaired')))
    return dict(segment=segment, paired=pairs, abandoned=sum(h['outcome'] == 3 for h in hosts.values()), pictures=len(keys), no_device_record=absent, unassembled=unassembled,
                dropped=dropped, skipped=skipped, repaired=repaired, overlap=overlap, game='game_us' in intervals,
                shown_over_median=sum(x > shown_median + 5000 for x in shown) if shown else 0,
                intervals={k: summarize(v) for k, v in intervals.items()}, events=hitches,
                losses=losses, network_first=summarize(network_first) if network_first else None,
                network_last=summarize(network_last) if network_last else None, uncertainty_us=max(bounds, default=None))


def read(path, summarize):
    try:
        manifest, tables = load(path)
    except (zipfile.BadZipFile, RuntimeError, EOFError, OverflowError, NotImplementedError) as error:
        raise ValueError('invalid timing archive') from error
    grouped = defaultdict(lambda: ({}, {}, [], []))
    ends = []
    for i, name in enumerate(('host.csv', 'device.csv', 'seconds.csv', 'clock.csv')):
        if i < 2 and name in tables:
            ends.append(name[:-4])
        for row in tables.get(name, []):
            target = grouped[row['segment']][i]
            if len(grouped) > 64:
                raise ValueError('too many timing segments')
            if i >= 2:
                target.append(row)
            elif row['picture'] in target:
                raise ValueError('duplicate picture')
            else:
                target[row['picture']] = row
    # A late join or an in-flight final picture limits the overlap. It does
    # not invalidate an explicit loss record with a matching send inside it.
    complete = (all(manifest.get(k) == 0 for k in ('host_lost', 'device_lost'))
                and manifest.get('partial', 0) in (0, 4, 5))
    segments = [analyze(k, *v, complete, summarize) for k, v in sorted(grouped.items()) if v[0] or v[1]]
    totals = {k: sum(s[k] for s in segments) for k in ('paired', 'pictures', 'no_device_record', 'unassembled',
                                                        'dropped', 'skipped', 'repaired', 'overlap', 'abandoned')}
    return dict(manifest=manifest, ends=ends, segments=segments, **totals)


def display(report):
    m = report['manifest']
    print(f"Included {' and '.join(report['ends'])}. Paired {report['paired']} of {report['pictures']} pictures.")
    print(f"Recorder losses, PC {m.get('host_lost', '?')}, device {m.get('device_lost', '?')}. "
          f"{report['no_device_record']} sent with no device record.")
    print(f"{report['abandoned']} abandoned on the PC, {report['dropped']} device drops, {report['skipped']} skipped, {report['repaired']} needed repair.")
    if m.get('partial'):
        print({1: 'No device consent response.', 2: 'Device declined.', 3: 'PC-only pickup.',
               4: 'Device joined after recording began.', 5: 'Incomplete device coverage.',
               6: 'PC did not participate.', 7: 'Transfer interrupted. Only device timings are included.'}
              .get(m['partial'], 'Incomplete coverage.'))
    if m.get('quota'):
        print('The size limit shortened the window.')
    if report['unassembled']:
        print(f"{report['unassembled']} sent but never assembled.")
    if report['overlap']:
        print('Sending overlapped encoding on some pictures.')
    if not report['segments']:
        print('No completed pictures in the window.')
    for s in report['segments']:
        print(f"Segment {s['segment']}.", end=' ')
        if s['uncertainty_us'] is not None:
            for name, label in [('network_first', 'First send to first arrival'), ('network_last', 'Last send to assembly')]:
                if s[name]:
                    print(f"{label} median {s[name]['median_ms']:.2f} ms.", end=' ')
            print(f"Clock uncertainty up to ±{s['uncertainty_us']/1000:.3f} ms including drift.")
        else:
            print('No bounded clock match. Showing same-clock intervals only.')
        if not s['game']:
            print('No game present intervals.')
        print(f"{len(s['events'])} long gaps. {s['shown_over_median']} shown gaps over median by more than 5 ms. "
              "A callback does not confirm scanout.")
        for k, values in s['intervals'].items():
            print(f"{STAGES[k]:20} p50 {values['median_ms']:.2f} p95 {values['p95_ms']:.2f} p99 {values['p99_ms']:.2f} ms")
        for loss in s['losses'][:5]:
            print(f"Picture {loss['picture']} {loss['reason']}.")
        for event in sorted(s['events'], key=lambda e: -max(e['intervals_us'].values()))[:5]:
            gaps = event['intervals_us']
            print(f"At {event['at_us']/1e6:.3f} s, picture {event['picture']}, first long interval at "
                  f"{STAGES[event['first']]} ({gaps[event['first']]/1000:.2f} ms).", end=' ')
            if 'last_sent_us' in gaps and 'assembled_us' in gaps:
                print(f"Sent {gaps['last_sent_us']/1000:.2f} ms apart, assembled {gaps['assembled_us']/1000:.2f} ms apart. "
                      'Transport, repair or receiver scheduling may contribute.', end='')
            print()
