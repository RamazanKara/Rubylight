"""Require one successful JUnit case per runnable test in the nextest archive."""
from collections import Counter
import json
from pathlib import Path
import sys
import xml.etree.ElementTree as ET


def verify(directory):
    suites = json.loads((directory / 'list.json').read_text(encoding='utf-8'))['rust-suites']
    expected = Counter((binary, name) for binary, suite in suites.items()
                       for name, case in suite['testcases'].items() if not case['ignored'])
    actual = Counter()
    for shard in (1, 2):
        report = ET.parse(directory / f'shard-{shard}.xml')
        cases = report.findall('./testsuite/testcase')
        if not cases or any(case.find(tag) is not None for case in cases for tag in ('failure', 'error', 'skipped')):
            raise ValueError(f'Shard {shard} is empty or has unsuccessful tests')
        actual.update((case.attrib['classname'], case.attrib['name']) for case in cases)
    if expected != actual:
        raise ValueError(f'Missing tests: {list(expected - actual)[:10]}, '
                         f'extra or repeated tests: {list(actual - expected)[:10]}')
    return len(actual)


if __name__ == '__main__':
    print(f'{verify(Path(sys.argv[1]))} tests passed exactly once across both shards')
