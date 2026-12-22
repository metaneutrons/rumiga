# Third-party source in Rumiga

This inventory covers imported sources and the runtime CPU fork. The application uses
GPL-3.0-only. Preserve the licence and attribution of each imported component
and check the notices on individual files before reusing them.

| Component | Origin and first Rumiga import | Terms and use |
| --- | --- | --- |
| [m68k](https://github.com/metaneutrons/m68k-rs/tree/next) | Ben Letchford, [m68k-rs](https://github.com/benletchford/m68k-rs), 0.19.0, [ff2b674](https://github.com/benletchford/m68k-rs/commit/ff2b67496f2b58185633ce32e6f45386f2519edc) | [MIT notice](LICENSES/m68k-MIT.txt). The [CPU fork](docs/m68k.md) is pinned in Cargo.lock. |
| [m68000](crates/m68000/) | Stovent, [m68000](https://github.com/Stovent/m68000), local version 0.2.3, [5d523fe](https://github.com/metaneutrons/rumiga/commit/5d523fe52b5deef47e3946ee801c5555daeaa485) | [MPL-2.0](https://mozilla.org/MPL/2.0/). Modified for `no_std` and used for differential tests. The [crate root](crates/m68000/src/lib.rs) additionally identifies GPL-3.0-only for that file. |

The m68000 import did not record its upstream revision. Preserve the original notices when
updating either fork. Git author counts alone cannot establish provenance.

See the [Vellum transfer register](docs/provenance/VELLUM_REUSE.md) for reuse
from that project. Cargo and web dependencies are recorded separately in
[Cargo.lock](Cargo.lock) and [pnpm-lock.yaml](web/pnpm-lock.yaml).
ROMs, disk images and local captures are private test inputs.

For each new import, record the upstream URL, exact version or revision,
authors, licence, notices and local changes. Keep the scope of any contributor
grant separate from rights in imported code.
