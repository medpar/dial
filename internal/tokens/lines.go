package tokens

import (
	"bufio"
	"bytes"
	"io"
)

// scanLines feeds each complete line of r to fn (without the newline) and
// returns how many bytes were consumed. A trailing line without a newline is
// only parsed when final is set: an append-only log may still be writing it.
// fn must not keep the slice.
func scanLines(r io.Reader, final bool, fn func(line []byte)) (int64, error) {
	br := bufio.NewReaderSize(r, 1<<20)
	var consumed int64
	var acc []byte
	for {
		chunk, err := br.ReadSlice('\n')
		if err == bufio.ErrBufferFull {
			acc = append(acc, chunk...)
			continue
		}
		if err == io.EOF {
			if final {
				rest := append(acc, chunk...)
				if len(bytes.TrimSpace(rest)) > 0 {
					fn(rest)
				}
				consumed += int64(len(rest))
			}
			return consumed, nil
		}
		if err != nil {
			return consumed, err
		}
		line := chunk
		if len(acc) > 0 {
			acc = append(acc, chunk...)
			line = acc
		}
		consumed += int64(len(line))
		line = line[:len(line)-1]
		if n := len(line); n > 0 && line[n-1] == '\r' {
			line = line[:n-1]
		}
		fn(line)
		acc = acc[:0]
	}
}
