interface Shape {
    function sides(self) -> int throws never
}

class Square {
    implements Shape {
        function sides(self) -> int { 4 }
        function sides(self) -> int { 5 }
    }
}

class Line {}

implements Shape for Line {
    function sides(self) -> int { 1 }
    function sides(self) -> int { 2 }
}
