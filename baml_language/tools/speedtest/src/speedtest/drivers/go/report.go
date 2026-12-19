package main

import (
	"encoding/json"
	"fmt"
	"os"
	"strconv"
	"time"
)

func text(value any) string {
	switch v := value.(type) {
	case string:
		return v
	case bool:
		return strconv.FormatBool(v)
	case int:
		return strconv.Itoa(v)
	case int64:
		return strconv.FormatInt(v, 10)
	}
	panic(fmt.Sprintf("speedtest: unsupported result type %T", value))
}

var sink any

func measure[T any](job func() T) {
	jobs, _ := strconv.Atoi(os.Args[1])
	warmup, _ := strconv.Atoi(os.Args[2])
	result := text(job())
	for i := 1; i < warmup; i++ {
		sink = job()
	}
	start := time.Now()
	for i := 0; i < jobs; i++ {
		sink = job()
	}
	elapsed := time.Since(start).Nanoseconds()
	out, _ := json.Marshal(map[string]any{"result": result, "elapsed_ns": elapsed, "jobs": jobs})
	fmt.Println(string(out))
}
