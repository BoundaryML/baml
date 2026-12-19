package com.boundaryml.baml.kotlin

import baml_bridge.Union2
import baml_bridge.Union3
import baml_bridge.Union4
import baml_bridge.Union5
import baml_bridge.Union6
import baml_bridge.Union7
import baml_bridge.Union8
import baml_bridge.Union9
import baml_bridge.Union10

@Suppress("UNCHECKED_CAST")
inline fun <T0, T1, R> Union2<T0, T1>.fold(
    arm0: (T0) -> R,
    arm1: (T1) -> R,
): R = when (this) {
    is Union2.Arm0<*, *> -> arm0(value as T0)
    is Union2.Arm1<*, *> -> arm1(value as T1)
    else -> throw IllegalStateException("unknown Union2 arm: " + this)
}

@Suppress("UNCHECKED_CAST")
fun <T0, T1> Union2<T0, T1>.arm0OrNull(): T0? =
    if (this is Union2.Arm0<*, *>) value as T0 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1> Union2<T0, T1>.arm1OrNull(): T1? =
    if (this is Union2.Arm1<*, *>) value as T1 else null

@Suppress("UNCHECKED_CAST")
inline fun <T0, T1, T2, R> Union3<T0, T1, T2>.fold(
    arm0: (T0) -> R,
    arm1: (T1) -> R,
    arm2: (T2) -> R,
): R = when (this) {
    is Union3.Arm0<*, *, *> -> arm0(value as T0)
    is Union3.Arm1<*, *, *> -> arm1(value as T1)
    is Union3.Arm2<*, *, *> -> arm2(value as T2)
    else -> throw IllegalStateException("unknown Union3 arm: " + this)
}

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2> Union3<T0, T1, T2>.arm0OrNull(): T0? =
    if (this is Union3.Arm0<*, *, *>) value as T0 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2> Union3<T0, T1, T2>.arm1OrNull(): T1? =
    if (this is Union3.Arm1<*, *, *>) value as T1 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2> Union3<T0, T1, T2>.arm2OrNull(): T2? =
    if (this is Union3.Arm2<*, *, *>) value as T2 else null

@Suppress("UNCHECKED_CAST")
inline fun <T0, T1, T2, T3, R> Union4<T0, T1, T2, T3>.fold(
    arm0: (T0) -> R,
    arm1: (T1) -> R,
    arm2: (T2) -> R,
    arm3: (T3) -> R,
): R = when (this) {
    is Union4.Arm0<*, *, *, *> -> arm0(value as T0)
    is Union4.Arm1<*, *, *, *> -> arm1(value as T1)
    is Union4.Arm2<*, *, *, *> -> arm2(value as T2)
    is Union4.Arm3<*, *, *, *> -> arm3(value as T3)
    else -> throw IllegalStateException("unknown Union4 arm: " + this)
}

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3> Union4<T0, T1, T2, T3>.arm0OrNull(): T0? =
    if (this is Union4.Arm0<*, *, *, *>) value as T0 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3> Union4<T0, T1, T2, T3>.arm1OrNull(): T1? =
    if (this is Union4.Arm1<*, *, *, *>) value as T1 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3> Union4<T0, T1, T2, T3>.arm2OrNull(): T2? =
    if (this is Union4.Arm2<*, *, *, *>) value as T2 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3> Union4<T0, T1, T2, T3>.arm3OrNull(): T3? =
    if (this is Union4.Arm3<*, *, *, *>) value as T3 else null

@Suppress("UNCHECKED_CAST")
inline fun <T0, T1, T2, T3, T4, R> Union5<T0, T1, T2, T3, T4>.fold(
    arm0: (T0) -> R,
    arm1: (T1) -> R,
    arm2: (T2) -> R,
    arm3: (T3) -> R,
    arm4: (T4) -> R,
): R = when (this) {
    is Union5.Arm0<*, *, *, *, *> -> arm0(value as T0)
    is Union5.Arm1<*, *, *, *, *> -> arm1(value as T1)
    is Union5.Arm2<*, *, *, *, *> -> arm2(value as T2)
    is Union5.Arm3<*, *, *, *, *> -> arm3(value as T3)
    is Union5.Arm4<*, *, *, *, *> -> arm4(value as T4)
    else -> throw IllegalStateException("unknown Union5 arm: " + this)
}

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4> Union5<T0, T1, T2, T3, T4>.arm0OrNull(): T0? =
    if (this is Union5.Arm0<*, *, *, *, *>) value as T0 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4> Union5<T0, T1, T2, T3, T4>.arm1OrNull(): T1? =
    if (this is Union5.Arm1<*, *, *, *, *>) value as T1 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4> Union5<T0, T1, T2, T3, T4>.arm2OrNull(): T2? =
    if (this is Union5.Arm2<*, *, *, *, *>) value as T2 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4> Union5<T0, T1, T2, T3, T4>.arm3OrNull(): T3? =
    if (this is Union5.Arm3<*, *, *, *, *>) value as T3 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4> Union5<T0, T1, T2, T3, T4>.arm4OrNull(): T4? =
    if (this is Union5.Arm4<*, *, *, *, *>) value as T4 else null

@Suppress("UNCHECKED_CAST")
inline fun <T0, T1, T2, T3, T4, T5, R> Union6<T0, T1, T2, T3, T4, T5>.fold(
    arm0: (T0) -> R,
    arm1: (T1) -> R,
    arm2: (T2) -> R,
    arm3: (T3) -> R,
    arm4: (T4) -> R,
    arm5: (T5) -> R,
): R = when (this) {
    is Union6.Arm0<*, *, *, *, *, *> -> arm0(value as T0)
    is Union6.Arm1<*, *, *, *, *, *> -> arm1(value as T1)
    is Union6.Arm2<*, *, *, *, *, *> -> arm2(value as T2)
    is Union6.Arm3<*, *, *, *, *, *> -> arm3(value as T3)
    is Union6.Arm4<*, *, *, *, *, *> -> arm4(value as T4)
    is Union6.Arm5<*, *, *, *, *, *> -> arm5(value as T5)
    else -> throw IllegalStateException("unknown Union6 arm: " + this)
}

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5> Union6<T0, T1, T2, T3, T4, T5>.arm0OrNull(): T0? =
    if (this is Union6.Arm0<*, *, *, *, *, *>) value as T0 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5> Union6<T0, T1, T2, T3, T4, T5>.arm1OrNull(): T1? =
    if (this is Union6.Arm1<*, *, *, *, *, *>) value as T1 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5> Union6<T0, T1, T2, T3, T4, T5>.arm2OrNull(): T2? =
    if (this is Union6.Arm2<*, *, *, *, *, *>) value as T2 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5> Union6<T0, T1, T2, T3, T4, T5>.arm3OrNull(): T3? =
    if (this is Union6.Arm3<*, *, *, *, *, *>) value as T3 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5> Union6<T0, T1, T2, T3, T4, T5>.arm4OrNull(): T4? =
    if (this is Union6.Arm4<*, *, *, *, *, *>) value as T4 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5> Union6<T0, T1, T2, T3, T4, T5>.arm5OrNull(): T5? =
    if (this is Union6.Arm5<*, *, *, *, *, *>) value as T5 else null

@Suppress("UNCHECKED_CAST")
inline fun <T0, T1, T2, T3, T4, T5, T6, R> Union7<T0, T1, T2, T3, T4, T5, T6>.fold(
    arm0: (T0) -> R,
    arm1: (T1) -> R,
    arm2: (T2) -> R,
    arm3: (T3) -> R,
    arm4: (T4) -> R,
    arm5: (T5) -> R,
    arm6: (T6) -> R,
): R = when (this) {
    is Union7.Arm0<*, *, *, *, *, *, *> -> arm0(value as T0)
    is Union7.Arm1<*, *, *, *, *, *, *> -> arm1(value as T1)
    is Union7.Arm2<*, *, *, *, *, *, *> -> arm2(value as T2)
    is Union7.Arm3<*, *, *, *, *, *, *> -> arm3(value as T3)
    is Union7.Arm4<*, *, *, *, *, *, *> -> arm4(value as T4)
    is Union7.Arm5<*, *, *, *, *, *, *> -> arm5(value as T5)
    is Union7.Arm6<*, *, *, *, *, *, *> -> arm6(value as T6)
    else -> throw IllegalStateException("unknown Union7 arm: " + this)
}

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6> Union7<T0, T1, T2, T3, T4, T5, T6>.arm0OrNull(): T0? =
    if (this is Union7.Arm0<*, *, *, *, *, *, *>) value as T0 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6> Union7<T0, T1, T2, T3, T4, T5, T6>.arm1OrNull(): T1? =
    if (this is Union7.Arm1<*, *, *, *, *, *, *>) value as T1 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6> Union7<T0, T1, T2, T3, T4, T5, T6>.arm2OrNull(): T2? =
    if (this is Union7.Arm2<*, *, *, *, *, *, *>) value as T2 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6> Union7<T0, T1, T2, T3, T4, T5, T6>.arm3OrNull(): T3? =
    if (this is Union7.Arm3<*, *, *, *, *, *, *>) value as T3 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6> Union7<T0, T1, T2, T3, T4, T5, T6>.arm4OrNull(): T4? =
    if (this is Union7.Arm4<*, *, *, *, *, *, *>) value as T4 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6> Union7<T0, T1, T2, T3, T4, T5, T6>.arm5OrNull(): T5? =
    if (this is Union7.Arm5<*, *, *, *, *, *, *>) value as T5 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6> Union7<T0, T1, T2, T3, T4, T5, T6>.arm6OrNull(): T6? =
    if (this is Union7.Arm6<*, *, *, *, *, *, *>) value as T6 else null

@Suppress("UNCHECKED_CAST")
inline fun <T0, T1, T2, T3, T4, T5, T6, T7, R> Union8<T0, T1, T2, T3, T4, T5, T6, T7>.fold(
    arm0: (T0) -> R,
    arm1: (T1) -> R,
    arm2: (T2) -> R,
    arm3: (T3) -> R,
    arm4: (T4) -> R,
    arm5: (T5) -> R,
    arm6: (T6) -> R,
    arm7: (T7) -> R,
): R = when (this) {
    is Union8.Arm0<*, *, *, *, *, *, *, *> -> arm0(value as T0)
    is Union8.Arm1<*, *, *, *, *, *, *, *> -> arm1(value as T1)
    is Union8.Arm2<*, *, *, *, *, *, *, *> -> arm2(value as T2)
    is Union8.Arm3<*, *, *, *, *, *, *, *> -> arm3(value as T3)
    is Union8.Arm4<*, *, *, *, *, *, *, *> -> arm4(value as T4)
    is Union8.Arm5<*, *, *, *, *, *, *, *> -> arm5(value as T5)
    is Union8.Arm6<*, *, *, *, *, *, *, *> -> arm6(value as T6)
    is Union8.Arm7<*, *, *, *, *, *, *, *> -> arm7(value as T7)
    else -> throw IllegalStateException("unknown Union8 arm: " + this)
}

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7> Union8<T0, T1, T2, T3, T4, T5, T6, T7>.arm0OrNull(): T0? =
    if (this is Union8.Arm0<*, *, *, *, *, *, *, *>) value as T0 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7> Union8<T0, T1, T2, T3, T4, T5, T6, T7>.arm1OrNull(): T1? =
    if (this is Union8.Arm1<*, *, *, *, *, *, *, *>) value as T1 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7> Union8<T0, T1, T2, T3, T4, T5, T6, T7>.arm2OrNull(): T2? =
    if (this is Union8.Arm2<*, *, *, *, *, *, *, *>) value as T2 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7> Union8<T0, T1, T2, T3, T4, T5, T6, T7>.arm3OrNull(): T3? =
    if (this is Union8.Arm3<*, *, *, *, *, *, *, *>) value as T3 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7> Union8<T0, T1, T2, T3, T4, T5, T6, T7>.arm4OrNull(): T4? =
    if (this is Union8.Arm4<*, *, *, *, *, *, *, *>) value as T4 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7> Union8<T0, T1, T2, T3, T4, T5, T6, T7>.arm5OrNull(): T5? =
    if (this is Union8.Arm5<*, *, *, *, *, *, *, *>) value as T5 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7> Union8<T0, T1, T2, T3, T4, T5, T6, T7>.arm6OrNull(): T6? =
    if (this is Union8.Arm6<*, *, *, *, *, *, *, *>) value as T6 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7> Union8<T0, T1, T2, T3, T4, T5, T6, T7>.arm7OrNull(): T7? =
    if (this is Union8.Arm7<*, *, *, *, *, *, *, *>) value as T7 else null

@Suppress("UNCHECKED_CAST")
inline fun <T0, T1, T2, T3, T4, T5, T6, T7, T8, R> Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8>.fold(
    arm0: (T0) -> R,
    arm1: (T1) -> R,
    arm2: (T2) -> R,
    arm3: (T3) -> R,
    arm4: (T4) -> R,
    arm5: (T5) -> R,
    arm6: (T6) -> R,
    arm7: (T7) -> R,
    arm8: (T8) -> R,
): R = when (this) {
    is Union9.Arm0<*, *, *, *, *, *, *, *, *> -> arm0(value as T0)
    is Union9.Arm1<*, *, *, *, *, *, *, *, *> -> arm1(value as T1)
    is Union9.Arm2<*, *, *, *, *, *, *, *, *> -> arm2(value as T2)
    is Union9.Arm3<*, *, *, *, *, *, *, *, *> -> arm3(value as T3)
    is Union9.Arm4<*, *, *, *, *, *, *, *, *> -> arm4(value as T4)
    is Union9.Arm5<*, *, *, *, *, *, *, *, *> -> arm5(value as T5)
    is Union9.Arm6<*, *, *, *, *, *, *, *, *> -> arm6(value as T6)
    is Union9.Arm7<*, *, *, *, *, *, *, *, *> -> arm7(value as T7)
    is Union9.Arm8<*, *, *, *, *, *, *, *, *> -> arm8(value as T8)
    else -> throw IllegalStateException("unknown Union9 arm: " + this)
}

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8> Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8>.arm0OrNull(): T0? =
    if (this is Union9.Arm0<*, *, *, *, *, *, *, *, *>) value as T0 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8> Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8>.arm1OrNull(): T1? =
    if (this is Union9.Arm1<*, *, *, *, *, *, *, *, *>) value as T1 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8> Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8>.arm2OrNull(): T2? =
    if (this is Union9.Arm2<*, *, *, *, *, *, *, *, *>) value as T2 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8> Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8>.arm3OrNull(): T3? =
    if (this is Union9.Arm3<*, *, *, *, *, *, *, *, *>) value as T3 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8> Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8>.arm4OrNull(): T4? =
    if (this is Union9.Arm4<*, *, *, *, *, *, *, *, *>) value as T4 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8> Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8>.arm5OrNull(): T5? =
    if (this is Union9.Arm5<*, *, *, *, *, *, *, *, *>) value as T5 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8> Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8>.arm6OrNull(): T6? =
    if (this is Union9.Arm6<*, *, *, *, *, *, *, *, *>) value as T6 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8> Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8>.arm7OrNull(): T7? =
    if (this is Union9.Arm7<*, *, *, *, *, *, *, *, *>) value as T7 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8> Union9<T0, T1, T2, T3, T4, T5, T6, T7, T8>.arm8OrNull(): T8? =
    if (this is Union9.Arm8<*, *, *, *, *, *, *, *, *>) value as T8 else null

@Suppress("UNCHECKED_CAST")
inline fun <T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, R> Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>.fold(
    arm0: (T0) -> R,
    arm1: (T1) -> R,
    arm2: (T2) -> R,
    arm3: (T3) -> R,
    arm4: (T4) -> R,
    arm5: (T5) -> R,
    arm6: (T6) -> R,
    arm7: (T7) -> R,
    arm8: (T8) -> R,
    arm9: (T9) -> R,
): R = when (this) {
    is Union10.Arm0<*, *, *, *, *, *, *, *, *, *> -> arm0(value as T0)
    is Union10.Arm1<*, *, *, *, *, *, *, *, *, *> -> arm1(value as T1)
    is Union10.Arm2<*, *, *, *, *, *, *, *, *, *> -> arm2(value as T2)
    is Union10.Arm3<*, *, *, *, *, *, *, *, *, *> -> arm3(value as T3)
    is Union10.Arm4<*, *, *, *, *, *, *, *, *, *> -> arm4(value as T4)
    is Union10.Arm5<*, *, *, *, *, *, *, *, *, *> -> arm5(value as T5)
    is Union10.Arm6<*, *, *, *, *, *, *, *, *, *> -> arm6(value as T6)
    is Union10.Arm7<*, *, *, *, *, *, *, *, *, *> -> arm7(value as T7)
    is Union10.Arm8<*, *, *, *, *, *, *, *, *, *> -> arm8(value as T8)
    is Union10.Arm9<*, *, *, *, *, *, *, *, *, *> -> arm9(value as T9)
    else -> throw IllegalStateException("unknown Union10 arm: " + this)
}

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>.arm0OrNull(): T0? =
    if (this is Union10.Arm0<*, *, *, *, *, *, *, *, *, *>) value as T0 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>.arm1OrNull(): T1? =
    if (this is Union10.Arm1<*, *, *, *, *, *, *, *, *, *>) value as T1 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>.arm2OrNull(): T2? =
    if (this is Union10.Arm2<*, *, *, *, *, *, *, *, *, *>) value as T2 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>.arm3OrNull(): T3? =
    if (this is Union10.Arm3<*, *, *, *, *, *, *, *, *, *>) value as T3 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>.arm4OrNull(): T4? =
    if (this is Union10.Arm4<*, *, *, *, *, *, *, *, *, *>) value as T4 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>.arm5OrNull(): T5? =
    if (this is Union10.Arm5<*, *, *, *, *, *, *, *, *, *>) value as T5 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>.arm6OrNull(): T6? =
    if (this is Union10.Arm6<*, *, *, *, *, *, *, *, *, *>) value as T6 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>.arm7OrNull(): T7? =
    if (this is Union10.Arm7<*, *, *, *, *, *, *, *, *, *>) value as T7 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>.arm8OrNull(): T8? =
    if (this is Union10.Arm8<*, *, *, *, *, *, *, *, *, *>) value as T8 else null

@Suppress("UNCHECKED_CAST")
fun <T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> Union10<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>.arm9OrNull(): T9? =
    if (this is Union10.Arm9<*, *, *, *, *, *, *, *, *, *>) value as T9 else null
