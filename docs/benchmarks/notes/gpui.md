# GPUI prototype notes (M0 Task 12)

## Dependency spike (2026-12-13)

Question: which GPUI crates can YAPP depend on with verifiable provenance?

| Crate | Version | crates.io owners | Repository field | Verdict |
|---|---|---|---|---|
| `gpui` | 0.3.0 | `github:zed-industries:crates-io` team plus Zed maintainers | zed-industries/gpui | **Use** |
| `gpui_platform` | 0.3.0 | `github:zed-industries:crates-io` team plus a Zed maintainer | zed-industries/gpui | **Use** (needed to create the application) |
| `gpui-pre` | 0.3.16 | one individual account, not on the Zed team | claims zed-industries/zed | **Reject**: the repository field points at Zed, but nothing ties the published code to a Zed commit |
| `gpui-component` | 0.13.0 | the same individual account | longbridge/gpui-kit | **Reject**: pins `gpui-pre =0.3.16` (and its `-apple`, `-platform`, … companions) |

Decision: official `gpui` and `gpui_platform` only. The prototype carries its own minimal
text input and list. The text input follows the IME pattern of the `examples/input.rs`
example shipped in the `gpui` crate (Apache-2.0).

Licences: `cargo deny check` passes (advisories, bans, licences, sources) with the GPUI
tree of 354 crates under the ADR-0001 allowlist.

Spike result: a hello window built with `gpui` 0.3.0 opens on macOS (mac-m5pro), renders
mixed CJK, emoji ZWJ and Arabic text, prints `YAPP_MARK first_frame`, and quits on its
own (debug build, first frame about 1.0 s).

### Build caveat: Metal shaders

`gpui_platform_macos` compiles its Metal shaders at build time, which needs Xcode's Metal
Toolchain component. That component is not installed on the reference machine (`cannot
execute tool 'metal' due to missing Metal Toolchain`). Installing it
(`xcodebuild -downloadComponent MetalToolchain`) changes the system outside this
repository, so it is left to the founder.

Until then, `yapp-gpui` builds with GPUI's `runtime_shaders` feature: shaders compile at
startup. This adds to startup time, so GPUI startup numbers taken this way overstate a
shipped build. Every GPUI startup result records the shader mode. Build with
`--no-default-features` for precompiled shaders once the toolchain is present.
