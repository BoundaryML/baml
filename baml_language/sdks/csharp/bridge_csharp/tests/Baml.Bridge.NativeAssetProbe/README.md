# BAML C# native-asset probe

`Baml.Bridge.NativeAssetProbe` (`0.0.0-b1`, `net10.0`) is a repository-only
single-RID native-asset NuGet package fixture for testing .NET RID asset
selection with `libbridge_cffi.so`. It is **not** a supported product package
and must never be published.

## Pack behavior

The project sets `EnableDefaultCompileItems=false`, `IncludeBuildOutput=false`,
and `SuppressDependenciesWhenPacking=true`, so the resulting `.nupkg` contains
only this `README.md` and a single native library.

Before `Pack`, the `RequireNativeProbeAsset` MSBuild target requires
`BamlNativeLibraryPath` to be set to an existing file path and packs it to
`runtimes/linux-x64/native/libbridge_cffi.so`:

```bash
dotnet pack Baml.Bridge.NativeAssetProbe.csproj \
  -p:BamlNativeLibraryPath=/path/to/libbridge_cffi.so
```

## Relationship to active packages

- **Active multi-RID gate fixture:** No active test project or CI gate currently
  references `Baml.Bridge.NativeAssetProbe`. Probe consumers importing
  `../Baml.NativeProbeMode.targets` (and configured via
  `../NuGet.EntryGates.Config`) use `../Baml.Bridge.MultiRidPackageProbe`
  (`0.0.0-b4`).
- **Production package:** The supported `baml-bridge` NuGet package is defined
  in `../../src/Baml.Bridge.csproj` and assembled by
  `../../tools/pack-product.sh`.
