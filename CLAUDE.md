# thread-engine

<!-- pixygon:workflow-start v3 -->
## Working in this repo

The shared rules, the Codex (look up any Pixygon term there before asking Anders) and how Pixygon works are in `~/repos/CLAUDE.md`, which every session under `~/repos` loads; this block adds only what is specific to a repo session.

1. **Start:** if your opening prompt has no `✦ Preflight <token>` line, run `pearl preflight` and begin your first reply with the line it prints. `git pull --ff-only` first; files other sessions left dirty stay theirs.
2. **UI work:** read the design canon `~/repos/pixygon-packages/@pixygon/design/tokens.mjs` first and keep THIS site's brand voice.
3. **Web/SPA:** crawlers must get real HTML: `@pixygon/seo` (prerender + `<PixygonSEO>`), never a hand-rolled prerender. Check it live with `pearl verify --only=crawler`.
4. **Finish:** `dyson ship > <scratchpad>/ship.log 2>&1` from the repo root is the last step. Never commit by hand or call the release endpoints. Flags: `--review`, `--dry`.

Workflow in full: [`Dyson/docs/WORKFLOW.md`](../Dyson/docs/WORKFLOW.md).

**Project ID**: `6ab77f0b770c9f31ae518718`

_Managed by `dyson standardize` (Dyson/src/cli/verbs/create/standardize-block.txt); edit it there._
<!-- pixygon:workflow-end -->

