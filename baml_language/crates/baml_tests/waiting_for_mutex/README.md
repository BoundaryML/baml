Tests of the removed `baml.sync.atomic`, kept word for word; nothing compiles this folder.
What is left are the reports of a deadlock. They come back when a scope that is stuck throws: port
each to `Mutex` and move it to the file of the same name.
