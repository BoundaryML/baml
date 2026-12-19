package baml_bridge;

public sealed interface Union6<T0, T1, T2, T3, T4, T5> extends BamlUnion permits Union6.Arm0, Union6.Arm1, Union6.Arm2, Union6.Arm3, Union6.Arm4, Union6.Arm5 {
    record Arm0<T0, T1, T2, T3, T4, T5>(T0 value) implements Union6<T0, T1, T2, T3, T4, T5> {}
    record Arm1<T0, T1, T2, T3, T4, T5>(T1 value) implements Union6<T0, T1, T2, T3, T4, T5> {}
    record Arm2<T0, T1, T2, T3, T4, T5>(T2 value) implements Union6<T0, T1, T2, T3, T4, T5> {}
    record Arm3<T0, T1, T2, T3, T4, T5>(T3 value) implements Union6<T0, T1, T2, T3, T4, T5> {}
    record Arm4<T0, T1, T2, T3, T4, T5>(T4 value) implements Union6<T0, T1, T2, T3, T4, T5> {}
    record Arm5<T0, T1, T2, T3, T4, T5>(T5 value) implements Union6<T0, T1, T2, T3, T4, T5> {}
}
