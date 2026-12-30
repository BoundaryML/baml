// `Self` in the bound of a method's own generic parameter names the
// implementor, which an interface-typed receiver has erased: a `Maker<Shape>`
// is not the `Maker<Circle>` that `Circle`'s implementation relies on.
interface OsgbMaker<T> {
    function make(self) -> T throws never
}

interface OsgbShape {
    type Unit

    function area(self) -> int throws never
    function combine<U extends OsgbMaker<Self>>(self, u: U) -> int throws never {
        u.make().area()
    }
    function measure<U extends OsgbMaker<Self.Unit>>(self, u: U) -> Self.Unit throws never {
        u.make()
    }
}

class OsgbCircle {
    radius: int

    implements OsgbShape {
        type Unit = int

        function area(self) -> int throws never { self.radius }
    }
}

class OsgbCircleMaker {
    implements OsgbMaker<OsgbCircle> {
        function make(self) -> OsgbCircle throws never { OsgbCircle { radius: 2 } }
    }

    implements OsgbMaker<int> {
        function make(self) -> int throws never { 3 }
    }
}

class OsgbShapeMaker {
    implements OsgbMaker<OsgbShape<Unit = int>> {
        function make(self) -> OsgbShape<Unit = int> throws never { OsgbCircle { radius: 1 } }
    }
}

function osgb_erased(x: OsgbShape<Unit = int>, u: OsgbShapeMaker) -> int throws never {
    x.combine(u)
 // ^^^^^^^^^^^^ !error
}

function osgb_erased_projection(x: OsgbShape<Unit = int>, u: OsgbCircleMaker) -> int throws never {
    x.measure(u)
 // ^^^^^^^^^^^^ int
}

function osgb_concrete(x: OsgbCircle, u: OsgbCircleMaker) -> int throws never {
    x.combine(u)
 // ^^^^^^^^^^^^ int
}

function osgb_bounded<T extends OsgbShape, U extends OsgbMaker<T>>(x: T, u: U) -> int throws never {
    x.combine(u)
 // ^^^^^^^^^^^^ int
}
