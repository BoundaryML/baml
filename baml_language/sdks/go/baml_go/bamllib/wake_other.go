//go:build !(darwin || linux)

package bamllib

import "os"

func pollable(int32) (*os.File, error) { return nil, errUnsupported }
