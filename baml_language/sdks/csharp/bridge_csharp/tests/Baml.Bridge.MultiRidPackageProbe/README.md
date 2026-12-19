# BAML C# multi-RID package probe

`Baml.Bridge.MultiRidPackageProbe` (`0.0.0-b4`, `net10.0`) is a repository-only
test fixture for exercising eight-RID NuGet packaging, RID asset selection, and
transitive build diagnostics. It is **not** the supported `baml-bridge` product
package and must never be published. The production package lives in
`../../src/Baml.Bridge.csproj` and is assembled by `../../tools/pack-product.sh`.

## Required pack inputs

The `RequireAllNativeProbeAssets` target (running before `PrepareForBuild` and
`Pack`) enforces two MSBuild properties:

- `BamlNativeAssetRoot`: directory containing a staged `runtimes/**/*` tree with
  exactly eight native assets (corresponding to the eight `artifacts.csharp`
  entries in `release/platforms.json`).
- `BamlGeneratedTargetsPath`: path to a generated `.targets` file packed into
  `buildTransitive/Baml.Bridge.MultiRidPackageProbe.targets`.

Generate the targets file from `Baml.Bridge.MultiRidPackageProbe.targets.in` by
substituting `@BAML_SUPPORTED_RIDS@` with the semicolon-separated
`.artifacts.csharp.rid` values from `release/platforms.json`. This keeps both
packaged native paths and transitive RID validation anchored to a single
platform contract.

## Transitive diagnostics and probe consumers

The generated `buildTransitive` targets enforce two build-time errors in
consuming projects:

- `BAML0010`: rejects unsupported `RuntimeIdentifier` / `RuntimeIdentifiers`
  values.
- `BAML0019`: rejects `PublishAot=true` (NativeAOT is unsupported in v1).

Sibling probe projects that import `../Baml.NativeProbeMode.targets`
(`Baml.Bridge.AbiLifetimeProbe`, `Baml.Bridge.NativeAotGuardProbe`, and
`Baml.Bridge.ProgramBootstrapProbe`) can consume this fixture in
`BamlNativeProbeMode=Package` mode from an isolated local feed configured via
`../NuGet.EntryGates.Config` and `BAML_NATIVE_PROBE_FEED` /
`BamlNativeProbeFeed`.
