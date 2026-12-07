# Changelog

All notable changes to **Thread Engine**. Format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); this file is
materialized from the Pixygon Changelog API — edit there, not here.

## [0.22.0] — 2026-12-07

_Chisel can now build worlds on height data you supply, such as a real place's measured terrain._

### Added
- Chisel worlds can now use ground you provide, such as a real place's measured height, instead of raising it from the recipe. Drainage, climate, soil and cover are worked out from that ground, which is left uncut in the distant view and only lightly roughened up close.
- Terrain simulation now has an adjustable shaping strength, from 0 to 1, that controls how much water and frost reshape the ground.

Codex impact: none

## [0.21.0] — 2026-12-07

### Added
- The Chisel library can now give a quick land height for any point without simulating water or erosion, cheap enough to draw a horizon tens of kilometres out. These heights stand a little higher and smoother than the eroded terrain of the same place.

Codex impact: none

## [0.20.0] — 2026-12-07

### Added
- Tree species have a new optional `spire` setting (0 to 1) that makes side branches shorter the higher they sit. High values give the narrowing cone of a spruce or fir, while the default of 0 leaves branch lengths as they were.

Codex impact: none

## [0.19.0] — 2026-12-07

### Added
- Chisel has a new entity system for endless worlds: things such as trees, stones and huts can be removed, changed or added cell by cell, and those edits are reapplied when a cell is loaded again. Only the changes need saving, as JSON text. This is a library building block, and this release does not yet connect it to a running world.

Codex impact: none

## [0.18.0] — 2026-12-07

### Added
- Endless terrain: ask for any tile of a landscape, in any order, and it lines up with its neighbours without seams. The same recipe gives the same world, and a coarser far view is available for distant scenery.
- Optional terrain provinces let one world hold lowlands, foothills and mountain ranges. You can also search a wide area for a spot that matches what you want, such as high ground or a shoreline.
- New procedural stones: boulders, blocks, slabs and pebbles with flat broken faces and crisp edges. The same settings always produce the same stone.
- Ferns join the default plant species, growing as rosettes of broad arching fronds in damp, wooded ground.

Codex impact: none

## [0.17.0] — 2026-12-03

### Added
- World creators can give interactions two new effects: toggle_light, to switch a light on or off, and set_state, to change a placed object (for example rotate, move or tint it) without writing any WASM. set_state acts on the interacted object unless you name another target. _(e8f1af0)_
- The model command has a new --critic (-c) option that prints a quality score with grounding and stability checks, warnings and suggestions. Use --diag <path> to also save a diagnostic image. _(e8f1af0)_

### Improved
- You can now use --publish on a model that has no recipe export; the model itself is sent to the Quarry. _(e8f1af0)_

### Fixed
- Despawn actions from scripted behaviors that don't specify a position now target the location of the object you interacted with, instead of the world origin. _(e8f1af0)_

Codex impact: none

## [0.16.0] — 2026-12-02

### Added
- The world manifest format now accepts a multi-part Chisel model or a Grove planting as a prefab's mesh source, and checks embedded models during validation.

### Changed
- Built-in material finishes, including stone, wood, metals, fabrics, leather and ceramics, have been retuned with gentler relief and shading, and many have updated colours, roughness or pattern scale. Existing models that use them will look different.

### Improved
- Model previews now have ambient occlusion for better contact shading, a soft glow around bright areas and slightly brighter exposure. Previews with opaque backgrounds are also gently sharpened to keep surface grain crisp.
- Wood, veined, layered stone, woven and brushed-metal textures have reworked patterns with finer detail, and surface relief from textures is much less embossed.

### Fixed
- Cylindrical and spherical texture mapping now uses consistent whole-number wraps across a shape to avoid mismatched bands and back seams. Flat caps and steps are mapped flat instead of forming bullseye patterns.

Codex impact: none

## [0.15.0] — 2026-12-02

### Added
- Added six new surface presets — verdigris, sandstone, celadon, velvet, obsidian, and mossy_ashlar — expanding the built-in material library for use on any model.

### Improved
- Rendered previews now use a physically based lighting pipeline with real studio HDR-style environment reflections, a clearcoat layer (for glazes, lacquer, and polished stone), and a cloth/velvet sheen lobe, giving materials like metal, glass, porcelain, and fabric a noticeably more realistic, photographic look.
- Preview renders now include a soft ground contact shadow beneath models and correct linear-light (gamma-aware) shading and tone mapping, reducing blown-out highlights and washed-out colors.
- Reworked the marble, granite, ashlar, terracotta, wood, metal, porcelain, linen, and leather material presets with richer color ramps, sharper relief, and more convincing grain/vein detail.
- Procedural wood grain and marble/porcelain vein patterns now render with more natural, asymmetric ring and seam profiles instead of looking symmetric and synthetic.

### Fixed
- Texture blending between material layers now smoothly interpolates normal maps and ambient occlusion, removing visible seams and lighting discontinuities at transition edges.

Codex impact: sys-chisel

## [0.14.0] — 2026-12-02

### Added
- Added an automated model critique tool that checks carved models for floating/disconnected parts, ground alignment, tipping stability, degenerate sliver triangles, and UV stretch — returning a quality score plus concrete, actionable suggestions for fixing issues.
- Primitives now support new shape modifiers: twist, taper, bevel, and true 3D surface displacement (fbm, voronoi/rock, strata, and flutes patterns) for carving boulders, fluted columns, and other organic or architectural detail directly into shapes.

### Changed
- Boolean groups and cuts now use consistent world-metric box UV projection instead of inheriting the seed part's UV mode, fixing UV smearing across perpendicular faces introduced by cuts. **(BREAKING)**
- Adjusted the ambient-occlusion-style surface shading curve for a subtler, more realistic wear/weathering look.

### Improved
- Raised the maximum mesh resolution cap from 96 to 128, allowing finer detail on more complex carved models.
- Meshing now applies crease-angle based normal splitting by default (38°), giving sharper, more accurate shading at hard edges created by boolean cuts and intersections.

Codex impact: sys-chisel, sys-grove, sys-terra, sys-loom

## [0.13.0] — 2026-12-01

### Removed
- The Reed mesh coordinator crate (`thread-reed`) is gone. It handled capability cards, deterministic leader election and fenced job leases. It has also been dropped from the crate list in the README. **(BREAKING)**
- Loom no longer depends on Reed or re-exports it, so code that used `loom::reed` must be changed. Leader election and job leases are no longer available through the engine. **(BREAKING)**

Codex impact: sys-loom, estate-reed

## [0.12.0] — 2026-12-01

### Added
- New Reed library (`thread-reed`), also available to Loom embedders as `loom::reed`. Machines describe their hardware, power state and toolchains with capability cards, and machines that see the same set of peers pick the same leader. Machines without a battery are preferred, followed by those running on mains power.
- Reed can list eligible workers, best first, with idle machines ahead of busy ones. It leaves out machines whose heartbeat is too old, that report a different version from the one you expect, or that are running on battery at 5% or less.
- Reed provides expiring job leases with ever-increasing fence tokens. Once another machine takes over an expired lease, write checks that use Reed's validation reject the previous holder's old token.

Codex impact: sys-loom, estate-reed

## [0.11.0] — 2026-10-02

### Added
- Single primitives (boxes, cylinders, cones, capsules, spheres, ellipsoids, tori) and lathes now export as exact, lightweight meshes built from their formula instead of being approximated by the surface-nets carver. This means crisp rounded edges, accurate normals, and far fewer triangles for simple parts.
- Exported models can now carry physical finishes — clearcoat, cloth-like sheen, glass transmission, and index-of-refraction — written as standard glTF material extensions, so they render correctly in three.js, Unity's glTFast, Blender, and other standard viewers.
- Cylinders now support a `rounded` option to soften both rims, useful for turned legs, coasters, and similar turned parts.
- A new `ellipsoid` primitive is available alongside existing shapes.

### Improved
- Carved meshes now show subtle, realistic wear shading — convex edges lighten and concave crevices darken slightly — giving surfaces a more natural, handcrafted look.
- Mesh vertices generated by the carve are now projected precisely onto the surface and normals are sampled more tightly, eliminating the faint quilting artifacts that previously appeared on flat faces and rounded edges.
- Exported glTF materials now correctly honor custom metallic and roughness values instead of always falling back to generic defaults.

## [0.10.0] — 2026-09-28

### Added
- `node scripts/species.mjs <codex-slug | prose.md | "prose…">` turns written prose into a grow recipe: an agent drafts the species rules, `thread grow` grows them and renders the turntable, life and year sheets, then a second look at those sheets against the prose accepts or revises for a round or two. Sheets land in `target/species/<slug>/` and the recipe beside the hand-made ones, so you can see what grew before you keep it. Drafting runs on your own Claude subscription through the local `claude` CLI — no API key needed.
- The Lantern Tree is now a species entry in the Codex (`recipes/lantern-tree.codex.md`), with the recipes that grow it — living and withered — recorded in its attributes, so the prose and the rules sit together on one page.
- `lantern-tree-drafted.grow.json` is the lantern tree as the drafter grew it from the Codex entry alone, without ever seeing the hand-tuned recipe. Kept side by side with the original for comparison.

### Changed
- The recipes guide now documents the species-from-prose workflow end to end — what the drafter is given, where the proof sheets land, and the reminder that if a plant isn't in the Codex you write its entry first.

### Improved
- Fruiting and blooming species now show their crop on preview turntables: a plain sphere is hung at every socket as a stand-in, so you can judge where and how many a species bears instead of looking at a bare tree.

## [0.9.0] — 2026-09-27

### Added
- Wind! Every plant now ships with its wind baked into the mesh — a slow whole-tree lean, each limb swinging on its own beat, and leaves trembling at the tips. Because the wood knows its own hierarchy, a stand of trees ripples instead of nodding in unison, and the same branch keeps its phase at every age and after every cut. Unity picks it up automatically through the Grove Wind shader; a mesh without the channels simply stands still.
- `thread grow --impostor` makes the last LOD for any model: eight views 45° apart rendered into a single atlas, standing on eight quads so the camera always sees the view taken from its own side. You get `<stem>.impostor.glb` plus `<stem>.atlas.png` to look at. It's an ordinary model with an ordinary cutout texture, so nothing downstream needs a special case.
- The previewer can now render a single view from any angle with a transparent backdrop, so tiles can be composited instead of always arriving on the studio gradient.

### Changed
- Exported models can now carry up to four UV sets (TEXCOORD_0 through TEXCOORD_3) rather than two, with each set written only when every vertex has one.

### Improved
- Turntable previews can now spin up to eight views instead of six.

### Fixed
- Textures with holes in them — leaf cards, impostor atlases — are now exported as proper cutouts and drawn as cutouts in the previewer, so engines no longer fill in the empty space with solid colour.

## [0.8.0] — 2026-09-27

### Added
- Every vertex of a tree now names the branch it belongs to, carried in the mesh's second UV set (low 16 bits in u, high 16 in v). A game can hit-test a swing straight against the wood — leaves included, at every LOD — and know exactly which branch it struck without asking the generator anything.
- A companion `<stem>.branches.json` ships next to every exported model, saying what each branch id means: its parent, level, where it sprouts, where it ends, its radius, and whether it's a stump. That turns a raw hit on the mesh into a cut at the right joint.
- Chopping is now part of a plant's state. `cut` takes a branch by id at the joint it sprouts from: what's left is a short capped stump with a `cut` socket at the wound facing the way the branch went, and everything beyond it — leaves and fruit included — is gone. The trunk has no joint and is ignored; felling stays a separate idea.
- `--fallen <id>` grows the part that dropped: the whole subtree exactly as it stood, same seed, same clock, same leaves and fruit, brought onto its own base so a game can spawn it at the `cut` socket with no rotation and it lines up with the wound.
- Harvesting is state too. `taken` picks a socket by name with the age it grows back at — leave the age out and it stays picked until the game says otherwise. A picked socket is simply absent; its neighbours are none the wiser.
- New CLI flags on `thread grow`: `--cut <id>…`, `--take <socket>[@age]…` and `--fallen <id>`. Ids read as a plain number, `0x…`, or a socket name, so you can paste whatever the tool just told you.

### Changed
- A plant's whole mutable state is still a short, flat list — `withered`, `cut`, `taken` — small enough to sync over a network or sit in a world placement, and it reads the same in a recipe file or a Quarry submission. Everything in it filters the plant the seed already decided; nothing grows anything new.
- `grow()` now takes the state by reference and `State` is no longer `Copy`, since it carries lists. Existing recipe files and callers passing only `withered` keep working unchanged. **(BREAKING)**
- Stumps are no longer mistaken for branch tips: they get a `cut` socket instead of a `tip` socket and grow no leaves, so nothing sprouts from a wound.

### Improved
- Exported models carry a second UV set only when every single vertex has one — a half-filled channel is left out entirely rather than shipping coordinates that lie. Models without it export byte-for-byte as before.

## [0.7.0] — 2026-09-27

### Added
- Plants now move through the year. A `season` from 0 to 1 wraps through bud, leaf, bloom, fruit, seed drop and bare: the crown fills and empties smoothly, and leaves turn gold before they drop. Evergreen species opt out with one flag.
- A plant now has a whole life, not just a growing-up. Past full size it goes mature, then old, then dying, each thinner in the crown than the last — same tree, same branches, just less of them. `seasons_of_life` (default 160) sets the arc.
- Blooms and fruit are declared per species as a crop — how many per tip, what share of tips bear, and the window in the year they're on the plant. Which tips bear is each tip's own answer, so the same tips bear every year and picking one says nothing about its neighbours. Out of season the sockets simply aren't there, so nothing hangs.
- A plant can now be dead standing. `"withered": true` is a state, not a second species: the same seed, the same branches in the same order with the same ids, bent further along the arc each was already drawing, pulled down, and with the colour drained out of the wood before it dims — because a dimmer blue is still a blue tree at night. Normal and ORM maps are untouched: dead wood keeps its grain.
- `thread grow --year sheet.png` is the year's proof sheet, the way `--life` is age's: the same individual six times at one scale, bud through bare, with the crown turning gold before it drops. `--season`, `--withered` and `--hang-kind` are the other new flags.

### Changed
- Sockets are now typed — `tip`, `bloom`, `fruit`, and `cut` reserved — and named `<kind>-<branch id>`. `--hang` takes `--hang-kind` to fill a particular kind, so lanterns hang at fruit sockets rather than anywhere a branch ends. **(BREAKING)**
- The withered tree recipe is now the lantern tree's own species and seed with one flag flipped, instead of a separately tuned species. Both halves of the Lantern Desert hold the same tree. The old hand-tuned silhouette is in git history if it's ever wanted back. **(BREAKING)**
- The recipe README now documents the year, the life curve's third field, crops-as-sockets, and what `wither` does — including why colour has to leave before light does.

### Fixed
- A twig asked to carry no leaves now grows none, instead of always forcing at least one — that's what makes a bare winter crown actually bare.

## [0.6.0] — 2026-09-26

### Added
- A plant is now a species, a seed and a clock — `thread grow --age <seasons>` shows the same individual as a sapling or a grown tree, and `--season <0..1>` says where in the year it stands. Age counts game ticks, never wall-clock days, so a world that runs a season every ten minutes and one that runs a season a month use the same numbers.
- `thread grow --life sheet.png` renders six ages of a plant in one frame at one scale — the proof sheet that shows growth as growth, instead of framing each age to fill its own tile and hiding the one thing age does.
- Sockets are named after the branch that ends there (`tip-<branch id>`) and carry that id, so a fruit picked or a branch cut leaves every other fruit alone, and Unity can find the same tip at every age and every level of detail. A tip is a branch with no children *yet*, so a sapling has sockets at the ends it actually has. **(BREAKING)**
- Preview rendering gained a `fill` knob for how much of the frame a model occupies, so a wide sheet holding a row of models can use the room it has instead of sizing everything to the classic turntable framing.

### Changed
- Recipe files gained `seed`, `age` and `season` alongside the species' own fields, plus a two-field life curve: `seasons_to_grown` (12 by default) and `sprout_size` (0.06). Leave the clock out and a file shows the grown plant, so existing recipes still read as themselves — but because branch addresses changed, they grow different *individuals* than before. `grove::grow` takes three arguments now, and `GrowRecipe` is an alias for the new `Species`. **(BREAKING)**

### Fixed
- Growing older no longer reshuffles a plant. Every branch's shape is now addressed from its path through the plant rather than drawn from a stream as the tree was built, so a sapling's branches are exactly the branches its grown self has, in the same places, pointing the same way.
- Coarser levels of detail now drop leaves instead of growing a different crown — the leaves that remain are the very same leaves, and a branch's wander is the same whether it's meshed with six segments or sixty.
