"""Fail-closed selection of a sole active Sway Wayland client; no clipboard/input."""
import json
import re
import sys
from pathlib import Path


def load(path):
    return json.loads(Path(path).read_text())


def valid_rect(rect):
    return isinstance(rect, dict) and all(type(rect.get(k)) is int for k in ("x", "y", "width", "height")) and rect["width"] > 0 and rect["height"] > 0


def contains(outer, inner):
    return (outer["x"] <= inner["x"] and outer["y"] <= inner["y"]
            and inner["x"] + inner["width"] <= outer["x"] + outer["width"]
            and inner["y"] + inner["height"] <= outer["y"] + outer["height"])


def verify_output(outputs, seats):
    active = [o for o in outputs if o.get("active") is True]
    if len(active) != 1 or len(seats) != 1:
        raise ValueError("not a single isolated active output and seat")
    output = active[0]
    if not re.fullmatch(r"HEADLESS-[0-9]+", output.get("name", "")):
        raise ValueError("unexpected backend output")
    if seats[0].get("name") != "seat0":
        raise ValueError("unexpected compositor seat")
    rect = output.get("rect")
    if not valid_rect(rect) or output.get("scale") != 1.0 or rect["width"] < 1024 or rect["height"] < 576:
        raise ValueError("invalid output bounds/scale")
    return output


def select(tree, output, pid):
    views = []
    def walk(node, named_output=None):
        if node.get("type") == "output":
            named_output = node.get("name")
        if node.get("shell") is not None or node.get("pid") is not None:
            views.append((node, named_output))
        for child in node.get("nodes", []) + node.get("floating_nodes", []):
            walk(child, named_output)
    walk(tree)
    if len(views) != 1:
        raise ValueError("expected exactly one compositor client")
    node, name = views[0]
    rect = node.get("rect")
    if (node.get("pid") != pid or node.get("shell") != "xdg_shell" or name != output["name"]
        or node.get("visible") is not True or node.get("focused") is not True
        or not valid_rect(rect) or not contains(output["rect"], rect)):
        raise ValueError("client ownership, native shell, visibility, focus or output mismatch")
    cid = node.get("id")
    if type(cid) is not int or cid <= 0:
        raise ValueError("invalid container id")
    return cid


def labels(text):
    # Prefer independently recognizable fixed app body labels. Home heading/rail
    # label may be absent on collapsed navigation; report its presence separately.
    text = " ".join(text.casefold().split())
    body = bool(re.search(r"\bno content sources\b", text))
    add = bool(re.search(r"\badd an addon\b", text))
    home = bool(re.search(r"\bhome\b", text))
    return body and add, home


def main():
    mode, *args = sys.argv[1:]
    try:
        if mode == "output":
            print(verify_output(load(args[0]), load(args[1]))["name"])
        elif mode == "owned":
            output = verify_output(load(args[0]), load(args[1]))
            print(select(load(args[2]), output, int(args[3])))
        elif mode == "labels":
            ok, home = labels(Path(args[0]).read_text())
            if not ok:
                return 1
            print("fixed local-profile body labels present; Home text=" + ("present" if home else "not observed"))
        elif mode == "command":
            result = load(args[0])
            if not isinstance(result, list) or len(result) != 1 or result[0].get("success") is not True:
                return 1
        else:
            return 2
    except (ValueError, KeyError, TypeError, OSError, AttributeError):
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
