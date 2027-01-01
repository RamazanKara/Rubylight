"""Read a bounded timing archive in memory. All deltas except network_last use one clock."""
import bisect
import json
import re
import statistics
import zipfile
from collections import defaultdict

PICTURE_BYTES = 15 << 18
MEMBERS = {'host.csv': (57600, PICTURE_BYTES), 'device.csv': (57600, PICTURE_BYTES),
           'clock.csv': (480, 512 << 10), 'seconds.csv': (242, 512 << 10), 'manifest.json': (1, 8192)}
STAGES = dict(game_us='game present', present_us='capture', acquired_us='acquire', published_us='publish',
              claimed_us='claim', submitted_us='encoder submission', encoded_us='encoding',
              first_sent_us='first send', last_sent_us='last send', first_packet_us='first packet',
              assembled_us='assembly', decoder_in_us='decoder input', decoder_out_us='decode',
              release_us='release', handoff_us='handoff', render_us='render callback')


def unique(pairs):
    if len(dict(pairs)) != len(pairs):
        raise ValueError('duplicate manifest key')
    return dict(pairs)


def parse_csv(name, data):
    if not data.endswith(b'\n') or data.count(b'\n') > MEMBERS[name][0] + 1:
        raise ValueError('truncated table or too many rows')
    header, *lines = data.decode('ascii').splitlines()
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
                or any(row.get(k, 0) < 0 for k in ('rtt_us', 'age_us', 'uncertainty_us', 'missing', 'repaired'))):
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
    return manifest, tables


def analyze(segment, hosts, devices, seconds, clocks, complete, summarize):
    clocks.sort(key=lambda c: c['at_us'])
    times = [c['at_us'] for c in clocks]
    intervals, events, delay, bounds = defaultdict(list), [], [], []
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
        overlap += int('first_sent_us' in h and h.get('encoded_us', 0) > h['first_sent_us'])
        if sent and complete and d.get('outcome') == 2 and 'assembled_us' not in d and d.get('missing', 0):
            unassembled += 1
        if sent and 'assembled_us' in d:
            at = d['assembled_us']
            i = bisect.bisect_right(times, at) - 1
            if i >= 0:
                c = clocks[i]
                age = c['age_us'] + at - times[i]
                if age <= 8_000_000 and max(c['rtt_us'], c['uncertainty_us']) <= 1_000_000:
                    delay.append(at - c['offset_us'] - h['last_sent_us'])
                    # 50 us/s drift in addition to the estimator's bound.
                    bounds.append(max(c['rtt_us'] / 2, c['uncertainty_us']) + age / 20000)
        current = {k: source[k] for k, source in zip(STAGES, [h]*9 + [d]*7) if k in source}
        if h.get('outcome') in (2, 3) or d.get('outcome') == 5:
            current.clear()
        if d.get('outcome') != 1:
            current.pop('render_us', None)
        if previous == n - 1:
            if current.get('render_us', 0) < stamps.get('render_us', -1):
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
    rates = [s['rate_mhz'] for s in seconds if s.get('rate_mhz')]
    period = statistics.median(observed) if observed else None
    if rates and not any(s.get('vrr') for s in seconds):
        period = 1e9 / statistics.median(rates)
    hitches = []
    for n, current, gaps in events:
        first = next((k for k, v in gaps.items() if period and v > period * 1.5), None)
        if first:
            hitches.append(dict(picture=n, at_us=current[first], first=first, intervals_us=gaps,
                                repaired=devices.get(n, {}).get('repaired')))
    return dict(segment=segment, paired=pairs, pictures=len(keys), no_device_record=absent, unassembled=unassembled,
                dropped=dropped, skipped=skipped, repaired=repaired, overlap=overlap, game='game_us' in intervals,
                shown_over_median=sum(x > shown_median + 5000 for x in shown) if shown else 0,
                intervals={k: summarize(v) for k, v in intervals.items()}, events=hitches,
                network_last=summarize(delay) if delay else None, uncertainty_us=max(bounds, default=None))


def read(path, summarize):
    try:
        manifest, tables = load(path)
    except (zipfile.BadZipFile, RuntimeError, EOFError, OverflowError) as error:
        raise ValueError('invalid timing archive') from error
    grouped = defaultdict(lambda: ({}, {}, [], []))
    ends = []
    for i, name in enumerate(('host.csv', 'device.csv', 'seconds.csv', 'clock.csv')):
        if i < 2 and name in tables:
            ends.append(name[:-4])
        for row in tables.get(name, []):
            target = grouped[row['segment']][i]
            if i >= 2:
                target.append(row)
            elif row['picture'] in target:
                raise ValueError('duplicate picture')
            else:
                target[row['picture']] = row
    complete = all(manifest.get(k) == 0 for k in ('host_lost', 'device_lost')) and not manifest.get('partial')
    segments = [analyze(k, *v, complete, summarize) for k, v in sorted(grouped.items()) if v[0] or v[1]]
    totals = {k: sum(s[k] for s in segments) for k in ('paired', 'pictures', 'no_device_record', 'unassembled',
                                                        'dropped', 'skipped', 'repaired', 'overlap')}
    return dict(manifest=manifest, ends=ends, segments=segments, **totals)


def display(report):
    m = report['manifest']
    print(f"Included {' and '.join(report['ends'])}. Paired {report['paired']} of {report['pictures']} pictures.")
    print(f"Recorder losses, PC {m.get('host_lost', '?')}, device {m.get('device_lost', '?')}. "
          f"{report['no_device_record']} sent with no device record.")
    print(f"{report['dropped']} device drops, {report['skipped']} skipped, {report['repaired']} needed repair.")
    if report['unassembled']:
        print(f"{report['unassembled']} sent but never assembled.")
    if report['overlap']:
        print('Sending overlapped encoding on some pictures.')
    for s in report['segments']:
        print(f"Segment {s['segment']}.", end=' ')
        if s['network_last']:
            print(f"Last send to assembly median {s['network_last']['median_ms']:.2f} ms, "
                  f"uncertainty up to ±{s['uncertainty_us']/1000:.3f} ms including drift.")
        else:
            print('No bounded clock match. Showing same-clock intervals only.')
        if not s['game']:
            print('No game present intervals.')
        print(f"{len(s['events'])} long gaps. {s['shown_over_median']} shown gaps over median by more than 5 ms. "
              "A callback does not confirm scanout.")
        for k, values in s['intervals'].items():
            print(f"{STAGES[k]:20} p50 {values['median_ms']:.2f} p95 {values['p95_ms']:.2f} p99 {values['p99_ms']:.2f} ms")
        for event in sorted(s['events'], key=lambda e: -max(e['intervals_us'].values()))[:5]:
            gaps = event['intervals_us']
            print(f"At {event['at_us']/1e6:.3f} s, picture {event['picture']}, first long interval at "
                  f"{STAGES[event['first']]} ({gaps[event['first']]/1000:.2f} ms).", end=' ')
            if 'last_sent_us' in gaps and 'assembled_us' in gaps:
                print(f"Sent {gaps['last_sent_us']/1000:.2f} ms apart, assembled {gaps['assembled_us']/1000:.2f} ms apart. "
                      'Transport, repair or receiver scheduling may contribute.', end='')
            print()
