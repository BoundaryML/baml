package baml_bridge;

public sealed interface Union8<T0, T1, T2, T3, T4, T5, T6, T7> extends BamlUnion permits Union8.Arm0, Union8.Arm1, Union8.Arm2, Union8.Arm3, Union8.Arm4, Union8.Arm5, Union8.Arm6, Union8.Arm7 {
    record Arm0<T0, T1, T2, T3, T4, T5, T6, T7>(T0 value) implements Union8<T0, T1, T2, T3, T4, T5, T6, T7> {}
    record Arm1<T0, T1, T2, T3, T4, T5, T6, T7>(T1 value) implements Union8<T0, T1, T2, T3, T4, T5, T6, T7> {}
    record Arm2<T0, T1, T2, T3, T4, T5, T6, T7>(T2 value) implements Union8<T0, T1, T2, T3, T4, T5, T6, T7> {}
    record Arm3<T0, T1, T2, T3, T4, T5, T6, T7>(T3 value) implements Union8<T0, T1, T2, T3, T4, T5, T6, T7> {}
    record Arm4<T0, T1, T2, T3, T4, T5, T6, T7>(T4 value) implements Union8<T0, T1, T2, T3, T4, T5, T6, T7> {}
    record Arm5<T0, T1, T2, T3, T4, T5, T6, T7>(T5 value) implements Union8<T0, T1, T2, T3, T4, T5, T6, T7> {}
    record Arm6<T0, T1, T2, T3, T4, T5, T6, T7>(T6 value) implements Union8<T0, T1, T2, T3, T4, T5, T6, T7> {}
    record Arm7<T0, T1, T2, T3, T4, T5, T6, T7>(T7 value) implements Union8<T0, T1, T2, T3, T4, T5, T6, T7> {}
}
