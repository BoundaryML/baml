package baml_bridge;

public sealed interface Union5<T0, T1, T2, T3, T4> extends BamlUnion permits Union5.Arm0, Union5.Arm1, Union5.Arm2, Union5.Arm3, Union5.Arm4 {
    record Arm0<T0, T1, T2, T3, T4>(T0 value) implements Union5<T0, T1, T2, T3, T4> {}
    record Arm1<T0, T1, T2, T3, T4>(T1 value) implements Union5<T0, T1, T2, T3, T4> {}
    record Arm2<T0, T1, T2, T3, T4>(T2 value) implements Union5<T0, T1, T2, T3, T4> {}
    record Arm3<T0, T1, T2, T3, T4>(T3 value) implements Union5<T0, T1, T2, T3, T4> {}
    record Arm4<T0, T1, T2, T3, T4>(T4 value) implements Union5<T0, T1, T2, T3, T4> {}
}
