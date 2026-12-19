package baml_bridge;

public sealed interface Union3<T0, T1, T2> extends BamlUnion permits Union3.Arm0, Union3.Arm1, Union3.Arm2 {
    record Arm0<T0, T1, T2>(T0 value) implements Union3<T0, T1, T2> {}
    record Arm1<T0, T1, T2>(T1 value) implements Union3<T0, T1, T2> {}
    record Arm2<T0, T1, T2>(T2 value) implements Union3<T0, T1, T2> {}
}
