"""Observe the 68000 STOP latch independently of PC equality and field markers."""

from uae import call


def instrument(source):
    # The 68000 CE path uses r->ir. Never tag the EC020 dispatch loop.
    anchor = "rumiga_ce_dispatch();\n\t\t\t\tr->opcode = r->ir;"
    if source.count(anchor) != 1:
        raise ValueError("Unexpected WinUAE 68000 dispatch hook")
    return source.replace(
        anchor,
        r"""
                static int last_stop = -1;
                if (!pixel_mode && !complete && last_stop != r->stopped) {
                    last_stop = r->stopped;
                    fprintf(stderr, "POLL %u %d\n", dispatches, last_stop);
                }
                """
        + anchor,
    )


def transitions(lines):
    return call("boot.transitions", lines=list(lines))


def save(root):
    # A subsequent video capture overwrites winuae.log.
    with (root / "winuae.log").open(errors="replace") as log:
        edges = transitions(log)
    (root / "stop.txt").write_text(
        "".join(f"POLL {index} {i % 2}\n" for i, index in enumerate(edges))
    )


def expand(lines, *, include_polls):
    return iter(call("boot.expand", lines=list(lines), include_polls=include_polls))
