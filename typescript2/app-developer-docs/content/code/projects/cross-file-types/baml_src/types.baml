class ReceiptItem {
  name: string
  quantity: int
  implements baml.Clone {}
}

class Receipt {
  items: ReceiptItem[]
}
