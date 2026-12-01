# thread-engine — the open half of the Thread

**The Thread** is an open, spatial successor to the web: addressable 3D worlds
that link to one another the way pages do. This repository is the reference
implementation of everything a browser needs in order to speak it — and it is
deliberately *not* a browser. [Infinite](https://pixygon.io) is the branded
browser built on these crates; this is the engine, the language, the mesher and
the tools, under a permissive licence, so that Infinite is not the only browser
anyone can build.

## The crates

| Crate | What it is |
|---|---|
| [`thread-manifest`](crates/infinite-manifest) | The **World Manifest** — the document format of the Thread, the "HTML" of a place. Renderer-agnostic. |
| [`thread-engine`](crates/loom) | **Loom** — the embeddable engine: resolution, veils, presence, Codex, the 2D-web reader. |
| [`weft-lang`](crates/weft) | **Weft** — the Thread's native code format. Content-addressed, verified, total program graphs that cannot diverge, allocate unboundedly, or lie about what they are. |
| [`thread-chisel`](crates/chisel) | **Chisel** — the mesher. Shape recipes and Weft model programs become PBR-complete meshes. Blender for agents, one word at a time. |
| [`thread-avatar`](crates/infinite-avatar) | Portable avatars (avatar-v0.1): slots, specs, the Portable Item Convention. No rendering. |
| [`thread-structured-id`](crates/thread-id) | The `CCSSNNNN` id scheme worlds address their parts with. |
| [`thread-cli`](crates/thread-cli) | `thread` — scaffold, validate, lint, model, build levels, publish, doctor a live host. |
| [`thread-conformance`](crates/thread-conformance) | Prove a corpus, a host or a relay honours the spec — **without** this implementation. |
| [`thread-relay`](crates/thread-relay) | A self-hostable presence relay. |
| [`thread-rendezvous`](crates/thread-rendezvous) | A self-hostable P2P signalling rendezvous. |
| [`thread-reed`](crates/reed) | **Reed** — the mesh coordinator: capability cards, deterministic leader election and fenced job leases. |
| [`weft-pack`](crates/weft-pack) | Weft package tooling. |

## Try it in two minutes

```bash
cargo install --path crates/thread-cli

thread level --figure hall \
    --args '["My Hall", 14, 5.2, 12, "classical", "marble", "dusk"]' \
    --no-store -o world.json
thread lint world.json
```

That is a complete, walkable, lint-clean hall — floor, walled colonnade, lit,
with a doorway out. `--no-store` means every model in it was meshed locally, so
the folder is self-contained and a rebuild is byte-identical.

## The specification

The normative documents live in **[Pixygon/thread-spec](https://github.com/Pixygon/thread-spec)**,
and there is deliberately **no copy of them here**. This repository had one for
a day; it was labelled "a snapshot of the same files" and was already a hundred
lines ahead of the standard it claimed to mirror — ten normative sections that
existed only in the implementation. A directory that says it is a copy and is
not is worse than no copy: it makes the wrong document look authoritative, and
it is how this drift happened in the first place.

**The spec is the standard and this is one implementation of it.** Where they
disagree, the spec is right and this is a bug.

`worlds/` is the reference constellation: nineteen conformant worlds, the same
ones served at `thread://pixygon.io`. Point the conformance suite at them:

```bash
cargo run -p thread-conformance -- worlds
```

## Releasing

```bash
./scripts/release.sh --dry      # the plan, and the checks, publishing nothing
./scripts/release.sh --patch    # bump, publish all eleven in dependency order
git tag v0.2.3 && git push origin v0.2.3   # binaries for people without Rust
```

The script exists because 0.2.0 was published by hand and four crates went out
carrying doc links to `../../../docs/spec/*.md` — paths that resolved in the
private monorepo they were written in and nowhere else. The fix had already
been made, in the other copy of the source. So the script publishes from the
repository it lives in, refuses a dirty tree, fails on a doc link that escapes
its crate, and afterwards **downloads what it just published** and checks the
bytes rather than the tree.

## Licence

MIT OR Apache-2.0, at your option.
