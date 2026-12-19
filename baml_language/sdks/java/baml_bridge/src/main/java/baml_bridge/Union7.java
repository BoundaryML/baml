package baml_bridge;

public sealed interface Union7<T0, T1, T2, T3, T4, T5, T6> extends BamlUnion permits Union7.Arm0, Union7.Arm1, Union7.Arm2, Union7.Arm3, Union7.Arm4, Union7.Arm5, Union7.Arm6 {
    record Arm0<T0, T1, T2, T3, T4, T5, T6>(T0 value) implements Union7<T0, T1, T2, T3, T4, T5, T6> {}
    record Arm1<T0, T1, T2, T3, T4, T5, T6>(T1 value) implements Union7<T0, T1, T2, T3, T4, T5, T6> {}
    record Arm2<T0, T1, T2, T3, T4, T5, T6>(T2 value) implements Union7<T0, T1, T2, T3, T4, T5, T6> {}
    record Arm3<T0, T1, T2, T3, T4, T5, T6>(T3 value) implements Union7<T0, T1, T2, T3, T4, T5, T6> {}
    record Arm4<T0, T1, T2, T3, T4, T5, T6>(T4 value) implements Union7<T0, T1, T2, T3, T4, T5, T6> {}
    record Arm5<T0, T1, T2, T3, T4, T5, T6>(T5 value) implements Union7<T0, T1, T2, T3, T4, T5, T6> {}
    record Arm6<T0, T1, T2, T3, T4, T5, T6>(T6 value) implements Union7<T0, T1, T2, T3, T4, T5, T6> {}
}
