"""Read the JSON and flat TOON layouts emitted in Muya's MCP text blocks."""
import json
import re
import sys

KEY = r'(?:[A-Za-z_][A-Za-z_0-9.]*|"(?:[^"\\]|\\.)*")'
TABLE = re.compile(rf"({KEY})?\[(\d+)\]\{{(.*)\}}:")
FIELD = re.compile(rf"({KEY}): (.*)")
QUOTED_OR_BARE = re.compile(r'"(?:[^"\\]|\\.)*"|[^,"]+')


def scalar(value):
    try:
        return json.loads(value, parse_constant=str)
    except json.JSONDecodeError:
        return value


def key_name(token):
    return json.loads(token) if token.startswith('"') else token


def cells(line, decode_value=scalar):
    values = []
    pos = 0
    while True:
        match = QUOTED_OR_BARE.match(line, pos)
        if match is None:
            raise ValueError("Missing TOON cell")
        values.append(decode_value(match[0]))
        pos = match.end()
        if pos == len(line):
            return values
        if line[pos] != ",":
            raise ValueError("Invalid TOON delimiter")
        pos += 1


def decode(text):
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        pass
    records = {}
    lines = iter(text.split("\n"))
    for line in lines:
        if table := TABLE.fullmatch(line):
            key, size, header = table.groups()
            fields = cells(header, key_name)
            rows = []
            for _ in range(int(size)):
                row = next(lines, "")
                if not row.startswith("  "):
                    raise ValueError("Missing TOON row")
                values = cells(row[2:])
                if len(values) != len(fields):
                    raise ValueError("Incorrect TOON row width")
                rows.append(dict(zip(fields, values)))
            if key is None:
                if records or next(lines, None) is not None:
                    raise ValueError("Unexpected TOON root table")
                return rows
            records[key_name(key)] = rows
        elif field := FIELD.fullmatch(line):
            records[key_name(field[1])] = scalar(field[2])
        else:
            raise ValueError("Unexpected TOON line")
    nested = records.pop("jobsJsonColumns", "")
    if nested:
        for job in records["jobs"]:
            for key in nested.split(","):
                if job[key] == "":
                    del job[key]
                elif job[key] is not None:
                    job[key] = json.loads(job[key])
    return records


def payload(reply):
    if "structuredContent" in reply:
        return reply["structuredContent"]
    index = 1 if reply.get("isError") and len(reply["content"]) > 1 else 0
    return decode(reply["content"][index]["text"])


if __name__ == "__main__":
    json.dump([payload(reply) for reply in json.load(sys.stdin)], sys.stdout)
