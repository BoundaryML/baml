// Forty layers of two interfaces that each require both interfaces of the
// layer below: 2^40 paths lead to the bottom, through 80 interfaces. A
// subtype check against a required interface must visit each interface once
// to finish. Native only: the VM does not treat a requiring interface as a
// subtype of the interfaces it requires.

interface Other {}
interface A0 {}
interface B0 {}
interface A1 requires A0, B0 {}
interface B1 requires A0, B0 {}
interface A2 requires A1, B1 {}
interface B2 requires A1, B1 {}
interface A3 requires A2, B2 {}
interface B3 requires A2, B2 {}
interface A4 requires A3, B3 {}
interface B4 requires A3, B3 {}
interface A5 requires A4, B4 {}
interface B5 requires A4, B4 {}
interface A6 requires A5, B5 {}
interface B6 requires A5, B5 {}
interface A7 requires A6, B6 {}
interface B7 requires A6, B6 {}
interface A8 requires A7, B7 {}
interface B8 requires A7, B7 {}
interface A9 requires A8, B8 {}
interface B9 requires A8, B8 {}
interface A10 requires A9, B9 {}
interface B10 requires A9, B9 {}
interface A11 requires A10, B10 {}
interface B11 requires A10, B10 {}
interface A12 requires A11, B11 {}
interface B12 requires A11, B11 {}
interface A13 requires A12, B12 {}
interface B13 requires A12, B12 {}
interface A14 requires A13, B13 {}
interface B14 requires A13, B13 {}
interface A15 requires A14, B14 {}
interface B15 requires A14, B14 {}
interface A16 requires A15, B15 {}
interface B16 requires A15, B15 {}
interface A17 requires A16, B16 {}
interface B17 requires A16, B16 {}
interface A18 requires A17, B17 {}
interface B18 requires A17, B17 {}
interface A19 requires A18, B18 {}
interface B19 requires A18, B18 {}
interface A20 requires A19, B19 {}
interface B20 requires A19, B19 {}
interface A21 requires A20, B20 {}
interface B21 requires A20, B20 {}
interface A22 requires A21, B21 {}
interface B22 requires A21, B21 {}
interface A23 requires A22, B22 {}
interface B23 requires A22, B22 {}
interface A24 requires A23, B23 {}
interface B24 requires A23, B23 {}
interface A25 requires A24, B24 {}
interface B25 requires A24, B24 {}
interface A26 requires A25, B25 {}
interface B26 requires A25, B25 {}
interface A27 requires A26, B26 {}
interface B27 requires A26, B26 {}
interface A28 requires A27, B27 {}
interface B28 requires A27, B27 {}
interface A29 requires A28, B28 {}
interface B29 requires A28, B28 {}
interface A30 requires A29, B29 {}
interface B30 requires A29, B29 {}
interface A31 requires A30, B30 {}
interface B31 requires A30, B30 {}
interface A32 requires A31, B31 {}
interface B32 requires A31, B31 {}
interface A33 requires A32, B32 {}
interface B33 requires A32, B32 {}
interface A34 requires A33, B33 {}
interface B34 requires A33, B33 {}
interface A35 requires A34, B34 {}
interface B35 requires A34, B34 {}
interface A36 requires A35, B35 {}
interface B36 requires A35, B35 {}
interface A37 requires A36, B36 {}
interface B37 requires A36, B36 {}
interface A38 requires A37, B37 {}
interface B38 requires A37, B37 {}
interface A39 requires A38, B38 {}
interface B39 requires A38, B38 {}
interface A40 requires A39, B39 {}
interface B40 requires A39, B39 {}

function keep(own x: A40) -> A40 throws never { x }

test "a deep requires lattice reaches its bottom" {
    own f: unknown = keep;
    assert.is_true(f is ((own x: A40) -> B0 throws never))
}

test "a deep requires lattice does not reach an unrelated interface" {
    own f: unknown = keep;
    assert.is_true(!(f is ((own x: A40) -> Other throws never)))
}
