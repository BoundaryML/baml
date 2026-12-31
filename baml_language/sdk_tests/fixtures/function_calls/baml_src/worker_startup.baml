function worker_startup_span_identity() -> bool {
  own reserved = trace.span().reserve();
  own id = reserved.id();
  id == reserved.id() && id != trace.span().reserve().id()
}
