"""Validate only trusted libtest summaries and explicitly named positive journeys."""
import json
import re
from pathlib import Path

IDENT = r"(?:[A-Za-z_][A-Za-z0-9_]*::)*real_desktop_[A-Za-z0-9_]+"
LISTED = re.compile(rf"({IDENT}): test")
LIST_SUMMARY = re.compile(r"(\d+) tests?, (\d+) benchmarks?")
RUNNING = re.compile(r"running (\d+) tests?")
RESULT = re.compile(rf"test ({IDENT}) \.\.\. (ok|FAILED|ignored(?:, .*)?)")
SUMMARY = re.compile(
    r"test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; "
    r"(\d+) ignored; (\d+) measured; (\d+) filtered out; finished in [0-9.]+s"
)
LIMIT = 16 * 1024 * 1024
MAX_JOURNEYS = 512
MAX_IDENTIFIER = 240
# Linux nuvio-gpui with offscreen-fixtures, filtered to ignored real_desktop_ tests.
MIN_JOURNEYS = 71

def safe_text(path):
    if Path(path).stat().st_size > LIMIT:
        raise ValueError("output-too-large")
    return Path(path).read_text(encoding="utf-8", errors="strict")

def discover(text, minimum=MIN_JOURNEYS):
    names, sums = [], []
    for line in text.splitlines():
        if not line:
            continue
        if m := LISTED.fullmatch(line):
            names.append(m.group(1))
        elif m := LIST_SUMMARY.fullmatch(line):
            sums.append(tuple(map(int, m.groups())))
        else:
            raise ValueError("unexpected-list-format")
    if len(names) > MAX_JOURNEYS or any(len(name)>MAX_IDENTIFIER for name in names):
        raise ValueError("discovery-receipt-too-large")
    if len(names) != len(set(names)):
        raise ValueError("duplicate-listed-test")
    if sums != [(len(names), 0)]:
        raise ValueError("invalid-list-summary")
    if len(names) < minimum:
        raise ValueError("too-few-discovered-journeys")
    return names

def verify(expected, output, exit_code):
    if len(expected)>MAX_JOURNEYS or len(expected) != len(set(expected)) or any(len(x)>MAX_IDENTIFIER or re.fullmatch(IDENT, x) is None for x in expected):
        raise ValueError("invalid-discovery-identifiers")
    outcomes, runs, sums = {}, [], []
    for line in output.splitlines():
        if m := RESULT.fullmatch(line):
            name, status = m.groups()
            if name in outcomes:
                raise ValueError("duplicate-result")
            if name not in expected:
                raise ValueError("unexpected-result")
            outcomes[name] = status.split(",")[0]
        elif m := RUNNING.fullmatch(line):
            runs.append(int(m.group(1)))
        elif m := SUMMARY.fullmatch(line):
            sums.append(m.groups())
        elif line.startswith("test result:") or (line.startswith("test ") and " ... " in line):
            raise ValueError("malformed-result")
        # Panic/log text is never serialized or printed.
    if runs != [len(expected)] or set(outcomes) != set(expected) or len(sums) != 1:
        raise ValueError("incomplete-run")
    summary, passed, failed, ignored, measured, filtered = sums[0]
    passed, failed, ignored, measured, filtered = map(int, (passed, failed, ignored, measured, filtered))
    if (passed, failed, ignored, measured) != (
        sum(v == "ok" for v in outcomes.values()),
        sum(v == "FAILED" for v in outcomes.values()),
        sum(v == "ignored" for v in outcomes.values()),
        0,
    ):
        raise ValueError("inconsistent-summary")
    ok = exit_code == 0 and summary == "ok" and passed == len(expected) and failed == ignored == 0
    return {
        "passed": ok, "discovered": len(expected), "passed_count": passed,
        "failed_count": failed, "ignored_count": ignored, "measured_count": measured,
        "filtered_count": filtered, "exit_code": exit_code,
        "journeys": [{"identifier": name, "status": outcomes[name]} for name in sorted(outcomes)],
    }

def emit(data):
    print(json.dumps(data, sort_keys=True))

def verify_single(name, output, exit_code):
    """Terse, exact-filter run: no per-test names appear in libtest's success marker."""
    if len(name)>MAX_IDENTIFIER or LISTED.fullmatch(name + ": test") is None:
        raise ValueError("invalid-single-identifier")
    runs, sums, markers = [], [], []
    for line in output.splitlines():
        if m := RUNNING.fullmatch(line):
            runs.append(int(m.group(1)))
        elif m := SUMMARY.fullmatch(line):
            sums.append(m.groups())
        elif line in (".", "F", "i"):
            markers.append(line)
        elif (line.startswith("test result:") or line.startswith("running ")
              or (line.startswith("test ") and " ... " in line)):
            raise ValueError("malformed-single-result")
        elif re.fullmatch(r"[.Fi]{2,}",line):
            raise ValueError("unexpected-terse-marker-count")
    if runs != [1] or len(sums)!=1:
        raise ValueError("incomplete-single-run")
    status,p,f,i,m,filtered=sums[0]
    p,f,i,m,filtered=map(int,(p,f,i,m,filtered))
    if p+f+i!=1 or m!=0:
        raise ValueError("inconsistent-single-summary")
    # Terse normal success emits one dot. Fail closed if noise breaks that marker.
    ok=exit_code==0 and status=="ok" and (p,f,i,m)==(1,0,0,0) and markers==["."]
    return {"identifier":name,"passed":ok,"passed_count":p,"failed_count":f,
            "ignored_count":i,"measured_count":m,"filtered_count":filtered,
            "exit_code":exit_code}
