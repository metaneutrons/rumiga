"""Observe the 68000 STOP latch independently of PC equality and field markers."""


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
    edges = []
    for line in lines:
        if line.startswith("POLL "):
            _, index, value = line.split()
            index, value = int(index), int(value)
            if value != len(edges) % 2 or (edges and index <= edges[-1]):
                raise ValueError("Invalid STOP transition")
            edges.append(index)
    if not edges or edges[0] != 0:
        raise ValueError("Missing running state at reset")
    return edges


def save(root):
    # A subsequent video capture overwrites winuae.log.
    with (root / "winuae.log").open(errors="replace") as log:
        edges = transitions(log)
    (root / "stop.txt").write_text(
        "".join(f"POLL {index} {i % 2}\n" for i, index in enumerate(edges))
    )


def expand(lines, *, include_polls):
    for line in lines:
        if " poll " not in line:
            yield line.strip()
            continue
        first, _, length, registers = line.strip().split(maxsplit=3)
        tick, count = int(first), int(length)
        if tick < 0 or count <= 0 or len(registers.split()) != 7:
            raise ValueError("Malformed STOP run")
        if include_polls:
            for i in range(count):
                yield f"{tick + 16 * i} poll {registers}"
