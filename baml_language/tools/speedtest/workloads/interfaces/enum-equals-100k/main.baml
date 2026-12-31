enum Status {
  Todo
  Doing
  Review
  Done
}

class Task {
  id: int
  status: Status
}

function advance(s: Status, n: int) -> Status {
  if (s == Status.Todo) { return Status.Doing; }
  if (s == Status.Doing) {
    if (n % 3 == 0) { return Status.Review; }
    return Status.Doing;
  }
  if (s == Status.Review) {
    if (n % 5 == 0) { return Status.Doing; }
    return Status.Done;
  }
  Status.Todo
}

function main() -> int {
  own tasks: Task[] = [];
  for (own i = 0; i < 1000; i += 1) {
    tasks.push(Task { id: i, status: Status.Todo });
  }
  own done = 0;
  for (own round = 0; round < 40; round += 1) {
    for (own t in tasks) {
      t.status = advance(t.status, t.id + round);
      if (t.status == Status.Done) { done += t.id % 7 + 1; }
    }
  }
  done
}
