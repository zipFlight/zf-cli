#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Reads an MCAP file written by ZipFlight with the reference reader and reports what is in
it, as a check that other tools can read it: the summary, every message (through the index and
again straight through the file), time order, the typed channels, attachments and metadata.

    pip install mcap
    python3 tools/check_mcap.py flight.mcap
"""
import json
import sys
from collections import Counter

from mcap.reader import make_reader
from mcap.stream_reader import StreamReader


def main(path: str) -> int:
    problems = []
    with open(path, "rb") as f:
        reader = make_reader(f)
        summary = reader.get_summary()
        if summary is None or summary.statistics is None:
            print("no summary: the file is not indexed")
            return 1
        stats = summary.statistics
        print(f"{path}: {stats.message_count:,} messages on {stats.channel_count} channels in "
              f"{stats.chunk_count} chunks, {(stats.message_end_time - stats.message_start_time) / 1e9:.1f} s")

        counts = Counter()
        last = 0
        out_of_order = 0
        samples = {}
        for schema, channel, message in reader.iter_messages():
            counts[channel.topic] += 1
            out_of_order += message.log_time < last
            last = max(last, message.log_time)
            if channel.topic not in samples:
                samples[channel.topic] = (schema.name, json.loads(message.data))
        if sum(counts.values()) != stats.message_count:
            problems.append(f"index gives {sum(counts.values())} messages, statistics say {stats.message_count}")
        if out_of_order:
            problems.append(f"{out_of_order} messages come before an earlier one in the index's order")

        # A stretch in the middle, through the chunk index alone.
        middle = (stats.message_start_time + stats.message_end_time) // 2
        try:
            stretch = reader.iter_messages(starting_at=middle, ending_before=middle + 5_000_000_000)
        except TypeError:  # readers before these names existed
            stretch = reader.iter_messages(start_time=middle, end_time=middle + 5_000_000_000)
        window = sum(1 for _ in stretch)
        print(f"  5 s from the middle: {window:,} messages")
        if stats.message_count > 1000 and window == 0:
            problems.append("no messages found in a window in the middle")

        for topic in ("/gps", "/tf", "/log"):
            if topic in samples:
                name, value = samples[topic]
                print(f"  {topic}: {counts[topic]:,} x {name}, first: {json.dumps(value)[:110]}")
        videos = {t: n for t, n in counts.items() if t.startswith("/video/")}
        for topic, n in videos.items():
            print(f"  {topic}: {n} pictures, {samples[topic][0]}")
        others = sorted(t for t in counts if t not in ("/gps", "/tf", "/log") and t not in videos)
        print(f"  {len(others)} message types, for example {', '.join(others[:6])}")

        for attachment in reader.iter_attachments():
            print(f"  attachment {attachment.name} ({attachment.media_type}): {len(attachment.data):,} bytes")
        for metadata in reader.iter_metadata():
            keys = list(metadata.metadata)
            print(f"  metadata {metadata.name}: {len(keys)} entries, e.g. {keys[:4]}")

    # Straight through the file, checking every checksum.
    with open(path, "rb") as f:
        straight = sum(1 for record in StreamReader(f, validate_crcs=True).records
                       if type(record).__name__ == "Message")
    if straight != stats.message_count:
        problems.append(f"reading straight through gives {straight} messages")

    for problem in problems:
        print("PROBLEM:", problem)
    print("ok" if not problems else f"{len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
