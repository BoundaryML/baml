package baml_bridge;

public sealed interface Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> extends BamlUnion permits Union10.Arm0, Union10.Arm1, Union10.Arm2, Union10.Arm3, Union10.Arm4, Union10.Arm5, Union10.Arm6, Union10.Arm7, Union10.Arm8, Union10.Arm9 {
    record Arm0<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T0 value) implements Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> {}
    record Arm1<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T1 value) implements Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> {}
    record Arm2<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T2 value) implements Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> {}
    record Arm3<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T3 value) implements Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> {}
    record Arm4<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T4 value) implements Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> {}
    record Arm5<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T5 value) implements Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> {}
    record Arm6<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T6 value) implements Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> {}
    record Arm7<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T7 value) implements Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> {}
    record Arm8<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T8 value) implements Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> {}
    record Arm9<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T9 value) implements Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> {}
}
