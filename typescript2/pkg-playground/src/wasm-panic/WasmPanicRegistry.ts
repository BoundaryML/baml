export class WasmPanicRegistry {
  private message = '';

  get() {
    return `${this.message}`;
  }

  clear() {
    this.message = '';
  }

  set_message(value: string) {
    this.message = `RuntimeError: ${value}`;
  }
}
