package baml_bridge;

public sealed interface Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8> extends BamlUnion permits Union9.Arm0, Union9.Arm1, Union9.Arm2, Union9.Arm3, Union9.Arm4, Union9.Arm5, Union9.Arm6, Union9.Arm7, Union9.Arm8 {
    record Arm0<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T0 value) implements Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8> {}
    record Arm1<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T1 value) implements Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8> {}
    record Arm2<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T2 value) implements Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8> {}
    record Arm3<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T3 value) implements Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8> {}
    record Arm4<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T4 value) implements Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8> {}
    record Arm5<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T5 value) implements Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8> {}
    record Arm6<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T6 value) implements Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8> {}
    record Arm7<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T7 value) implements Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8> {}
    record Arm8<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T8 value) implements Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8> {}
}
