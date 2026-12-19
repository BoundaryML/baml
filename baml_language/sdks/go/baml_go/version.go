package baml_go

const BridgeRuntimeName = "github.com/boundaryml/baml-go"
const ToolchainVersion = "0.28.0"
const BridgeRuntimeVersion = "v0.28.0"
const DefaultRuntimeVersion = ToolchainVersion

func requiredRuntimeVersion() string {
	return ToolchainVersion
}

func GetToolchainVersion() string     { return ToolchainVersion }
func GetBridgeRuntimeVersion() string { return BridgeRuntimeVersion }
