package tokens

import "errors"

// A minimal protobuf wire-format reader: Antigravity stores its per-step
// metadata as serialized protobufs without a published schema, so dial walks
// the fields it needs by number.

var errPB = errors.New("malformed protobuf")

func pbVarint(b []byte) (uint64, int) {
	var v uint64
	for i := 0; i < len(b) && i < 10; i++ {
		c := b[i]
		v |= uint64(c&0x7f) << (7 * uint(i))
		if c < 0x80 {
			return v, i + 1
		}
	}
	return 0, 0
}

// pbWalk calls fn for every top-level field; bs holds length-delimited payloads.
// fn returns false to stop early.
func pbWalk(b []byte, fn func(num int, wire int, v uint64, bs []byte) bool) error {
	for len(b) > 0 {
		key, n := pbVarint(b)
		if n == 0 {
			return errPB
		}
		b = b[n:]
		num, wire := int(key>>3), int(key&7)
		switch wire {
		case 0:
			v, n := pbVarint(b)
			if n == 0 {
				return errPB
			}
			b = b[n:]
			if !fn(num, wire, v, nil) {
				return nil
			}
		case 1:
			if len(b) < 8 {
				return errPB
			}
			var v uint64
			for i := 7; i >= 0; i-- {
				v = v<<8 | uint64(b[i])
			}
			b = b[8:]
			if !fn(num, wire, v, nil) {
				return nil
			}
		case 2:
			l, n := pbVarint(b)
			if n == 0 || uint64(len(b)-n) < l {
				return errPB
			}
			bs := b[n : n+int(l)]
			b = b[n+int(l):]
			if !fn(num, wire, 0, bs) {
				return nil
			}
		case 5:
			if len(b) < 4 {
				return errPB
			}
			v := uint64(b[0]) | uint64(b[1])<<8 | uint64(b[2])<<16 | uint64(b[3])<<24
			b = b[4:]
			if !fn(num, wire, v, nil) {
				return nil
			}
		default:
			return errPB
		}
	}
	return nil
}

// pbMsg indexes the first occurrence of each field of one message.
type pbMsg struct {
	ints  map[int]uint64
	bytes map[int][]byte
}

func pbParse(b []byte) (pbMsg, bool) {
	m := pbMsg{ints: map[int]uint64{}, bytes: map[int][]byte{}}
	err := pbWalk(b, func(num, wire int, v uint64, bs []byte) bool {
		if wire == 2 {
			if _, ok := m.bytes[num]; !ok {
				m.bytes[num] = bs
			}
		} else if _, ok := m.ints[num]; !ok {
			m.ints[num] = v
		}
		return true
	})
	return m, err == nil
}

func (m pbMsg) int(num int) int64 { return int64(m.ints[num]) }

func (m pbMsg) str(num int) string { return string(m.bytes[num]) }

func (m pbMsg) sub(num int) (pbMsg, bool) {
	b, ok := m.bytes[num]
	if !ok {
		return pbMsg{}, false
	}
	return pbParse(b)
}
