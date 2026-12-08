// prune removes the top-level declarations of Go test files that do not
// compile (because they use functions the native back end does not
// generate), one round per compiler run, and records what it removed.
//
// usage: prune <module dir> <report file>
package main

import (
	"bufio"
	"bytes"
	"fmt"
	"go/ast"
	"go/parser"
	"go/printer"
	"go/token"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
)

var errLine = regexp.MustCompile(`^(?:vet: )?(?:\./)?([^\s:]+\.go):(\d+):(\d+): (.*)$`)

func main() {
	dir, report := os.Args[1], os.Args[2]
	rep, _ := os.Create(report)
	defer rep.Close()
	for round := 0; round < 300; round++ {
		cmd := exec.Command("go", "test", "-gcflags=-e", "-c", "-o", os.DevNull, ".")
		cmd.Dir = dir
		out, err := cmd.CombinedOutput()
		if err == nil {
			fmt.Println("compiles after", round, "rounds")
			return
		}
		type hit struct {
			line int
			msg  string
		}
		hits := map[string][]hit{}
		sc := bufio.NewScanner(bytes.NewReader(out))
		for sc.Scan() {
			m := errLine.FindStringSubmatch(strings.TrimSpace(sc.Text()))
			if m == nil || !strings.HasSuffix(m[1], "_test.go") {
				continue
			}
			ln, _ := strconv.Atoi(m[2])
			hits[m[1]] = append(hits[m[1]], hit{ln, m[4]})
		}
		if len(hits) == 0 {
			fmt.Println(string(out))
			os.Exit(1)
		}
		for file, hs := range hits {
			path := filepath.Join(dir, file)
			fset := token.NewFileSet()
			f, err := parser.ParseFile(fset, path, nil, parser.ParseComments)
			if err != nil {
				panic(err)
			}
			removeDecl := map[ast.Decl]string{}
			removeSpec := map[ast.Spec]string{}
			for _, h := range hs {
				for _, d := range f.Decls {
					start, end := fset.Position(d.Pos()).Line, fset.Position(d.End()).Line
					if h.line < start || h.line > end {
						continue
					}
					if g, ok := d.(*ast.GenDecl); ok && len(g.Specs) > 1 {
						for _, s := range g.Specs {
							if h.line >= fset.Position(s.Pos()).Line && h.line <= fset.Position(s.End()).Line {
								removeSpec[s] = h.msg
							}
						}
					} else {
						removeDecl[d] = h.msg
					}
				}
			}
			var kept []ast.Decl
			for _, d := range f.Decls {
				if msg, ok := removeDecl[d]; ok {
					fmt.Fprintf(rep, "%s\t%s\t%s\n", file, declName(d), msg)
					continue
				}
				if g, ok := d.(*ast.GenDecl); ok && len(removeSpec) > 0 {
					var specs []ast.Spec
					for _, s := range g.Specs {
						if msg, ok := removeSpec[s]; ok {
							fmt.Fprintf(rep, "%s\t%s\t%s\n", file, specName(s), msg)
							continue
						}
						specs = append(specs, s)
					}
					if len(specs) == 0 {
						continue
					}
					g.Specs = specs
				}
				kept = append(kept, d)
			}
			f.Decls = kept
			f.Comments = nil
			var buf bytes.Buffer
			if err := printer.Fprint(&buf, fset, f); err != nil {
				panic(err)
			}
			src := buf.Bytes()
			// Drop imports that became unused: rerun handles "imported and not used".
			os.WriteFile(path, src, 0o644)
		}
		fixImports(dir)
	}
	fmt.Println("gave up")
	os.Exit(1)
}

// fixImports removes imports the compiler reports as unused.
func fixImports(dir string) {
	cmd := exec.Command("go", "test", "-gcflags=-e", "-c", "-o", os.DevNull, ".")
	cmd.Dir = dir
	out, _ := cmd.CombinedOutput()
	sc := bufio.NewScanner(bytes.NewReader(out))
	unused := map[string][]string{}
	re := regexp.MustCompile(`^(?:vet: )?(?:\./)?([^\s:]+\.go):\d+:\d+: "([^"]+)" imported( as \w+)? and not used`)
	for sc.Scan() {
		if m := re.FindStringSubmatch(strings.TrimSpace(sc.Text())); m != nil {
			unused[m[1]] = append(unused[m[1]], m[2])
		}
	}
	for file, paths := range unused {
		path := filepath.Join(dir, file)
		fset := token.NewFileSet()
		f, err := parser.ParseFile(fset, path, nil, 0)
		if err != nil {
			continue
		}
		drop := map[string]bool{}
		for _, p := range paths {
			drop[p] = true
		}
		for _, d := range f.Decls {
			g, ok := d.(*ast.GenDecl)
			if !ok || g.Tok != token.IMPORT {
				continue
			}
			var specs []ast.Spec
			for _, s := range g.Specs {
				p, _ := strconv.Unquote(s.(*ast.ImportSpec).Path.Value)
				if !drop[p] {
					specs = append(specs, s)
				}
			}
			g.Specs = specs
		}
		var buf bytes.Buffer
		printer.Fprint(&buf, fset, f)
		os.WriteFile(path, buf.Bytes(), 0o644)
	}
}

func declName(d ast.Decl) string {
	switch x := d.(type) {
	case *ast.FuncDecl:
		return x.Name.Name
	case *ast.GenDecl:
		var names []string
		for _, s := range x.Specs {
			names = append(names, specName(s))
		}
		sort.Strings(names)
		return strings.Join(names, ",")
	}
	return "?"
}

func specName(s ast.Spec) string {
	switch x := s.(type) {
	case *ast.ValueSpec:
		var n []string
		for _, id := range x.Names {
			n = append(n, id.Name)
		}
		return "var " + strings.Join(n, ",")
	case *ast.TypeSpec:
		return "type " + x.Name.Name
	}
	return "?"
}
