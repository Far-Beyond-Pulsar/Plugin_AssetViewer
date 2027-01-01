# Asset Viewer

Look at model files, meshes and images in the Pulsar editor. Assign materials to a mesh's slots, and split or pack the channels of an image.

## Getting started

In **Files**, double-click an `.fbx`, `.mesh` or `.png` file.

## What you need

Pulsar. The plugin comes with the engine and is on by default, so there is nothing to install. A project can turn it off in its `Pulsar.toml`:

```toml
[plugins]
"pulsar.asset_viewer" = false
```

- The Materials and Meshes plugins, which also come with Pulsar.

## What it opens

| File | What the viewer does |
|---|---|
| `.fbx` | Shows a model source file |
| `.mesh` | Shows a native mesh, its sections and diagnostic views (normals, UV 1, UV 2). Assigns a default material to each slot and edits the asset's settings; both can be edited live by several people |
| `.png` | Shows an image and its channels, splits it into one file per channel, and packs channels from several images into a new texture |

It is an editor tool (`editor_only`): a game never links it. It reads mesh and
material assets through the meshes and materials plugins, so their formats and
their one material compiler stay there. `.mesh` files are cooked by this
plugin's file type, which ships the impostor atlases baked for a mesh beside it.

## For developers

`pulsar.asset_viewer` ("Asset Viewer") is a plugin of
[Pulsar-Native](https://github.com/Far-Beyond-Pulsar/Pulsar-Native), which
vendors this repository as a git submodule at `plugins/vendor/asset_viewer`. A
project turns it on or off in its `Pulsar.toml` (`[plugins]`).

### Layout

| Path | What |
|---|---|
| `src/lib.rs` | The plugin and its file types, and how a `.mesh` is cooked |
| `src/builtin_provider.rs` | Registration with the editor |
| `src/editor/` | The panels: the mesh viewport, slot materials, image channels and packing, shared editing |
| `examples_assets/` | One set of example files per file type, shown read-only in the editor |

### Building and testing

This plugin's crates are members of Pulsar-Native's workspace (their
dependencies are `workspace = true`), so it builds only inside a Pulsar-Native
checkout:

```bash
git clone --recursive https://github.com/Far-Beyond-Pulsar/Pulsar-Native
cd Pulsar-Native
cargo check -p asset_viewer_plugin --tests
cargo test -p asset_viewer_plugin
```

A change that spans this plugin and Pulsar-Native merges dependency-first:
merge here, re-pin `plugins/vendor/asset_viewer` in Pulsar-Native to this
repository's `main`, then merge the Pulsar-Native PR (Pulsar-Native's
`.agents/CRATES.md`, "Submodule pins").
