package baml_bridge;

public sealed interface Union2<T0, T1> extends BamlUnion permits Union2.Arm0, Union2.Arm1 {
    record Arm0<T0, T1>(T0 value) implements Union2<T0, T1> {}
    record Arm1<T0, T1>(T1 value) implements Union2<T0, T1> {}
}
