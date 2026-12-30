class Function {
  returns: Type
  throws: Type?
  body: Block
}

class Class {
  implements: Implements[]
  methods: Function[]

  implements Printable {
    function print(self) -> string throws PrintError {
      "class"
    }
  }
}
