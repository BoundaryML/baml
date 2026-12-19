package baml_bridge;

public sealed interface Union4<T0, T1, T2, T3> extends BamlUnion permits Union4.Arm0, Union4.Arm1, Union4.Arm2, Union4.Arm3 {
    record Arm0<T0, T1, T2, T3>(T0 value) implements Union4<T0, T1, T2, T3> {}
    record Arm1<T0, T1, T2, T3>(T1 value) implements Union4<T0, T1, T2, T3> {}
    record Arm2<T0, T1, T2, T3>(T2 value) implements Union4<T0, T1, T2, T3> {}
    record Arm3<T0, T1, T2, T3>(T3 value) implements Union4<T0, T1, T2, T3> {}
}
