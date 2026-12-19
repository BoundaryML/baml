package baml_bridge.internal;

import java.nio.charset.StandardCharsets;
import java.util.Arrays;

public final class WireReader {
    private final byte[] buf;
    private int pos;
    private final int end;

    public WireReader(byte[] buf) {
        this(buf, 0, buf.length);
    }

    private WireReader(byte[] buf, int offset, int length) {
        this.buf = buf;
        this.pos = offset;
        this.end = offset + length;
    }

    public boolean hasRemaining() {
        return pos < end;
    }

    public int readTag() {
        return (int) readVarint();
    }

    public static int fieldOf(int tag) {
        return tag >>> 3;
    }

    public static int wireOf(int tag) {
        return tag & 0x7;
    }

    public long readVarint() {
        long result = 0;
        int shift = 0;
        while (true) {
            if (pos >= end) {
                throw new IllegalStateException("truncated varint");
            }
            int b = buf[pos++] & 0xFF;
            result |= (long) (b & 0x7F) << shift;
            if ((b & 0x80) == 0) {
                return result;
            }
            shift += 7;
            if (shift >= 64) {
                throw new IllegalStateException("malformed varint (exceeds 64 bits)");
            }
        }
    }

    public double readDouble() {
        if (pos + 8 > end) {
            throw new IllegalStateException("truncated fixed64");
        }
        long bits = 0;
        for (int i = 0; i < 8; i++) {
            bits |= (long) (buf[pos++] & 0xFF) << (8 * i);
        }
        return Double.longBitsToDouble(bits);
    }

    public byte[] readBytes() {
        int len = (int) readVarint();
        if (len < 0 || pos + len > end) {
            throw new IllegalStateException("length-delimited field overruns buffer");
        }
        byte[] out = Arrays.copyOfRange(buf, pos, pos + len);
        pos += len;
        return out;
    }

    public String readString() {
        return new String(readBytes(), StandardCharsets.UTF_8);
    }

    public WireReader readMessage() {
        int len = (int) readVarint();
        if (len < 0 || pos + len > end) {
            throw new IllegalStateException("embedded message overruns buffer");
        }
        WireReader sub = new WireReader(buf, pos, len);
        pos += len;
        return sub;
    }

    public void skipField(int wireType) {
        switch (wireType) {
            case WireWriter.WIRE_VARINT:
                readVarint();
                break;
            case WireWriter.WIRE_FIXED64:
                advance(8);
                break;
            case WireWriter.WIRE_LEN:
                advance((int) readVarint());
                break;
            case 5:
                advance(4);
                break;
            default:
                throw new IllegalStateException("unsupported wire type " + wireType);
        }
    }

    private void advance(int n) {
        if (n < 0 || pos + n > end) {
            throw new IllegalStateException("skip overruns buffer");
        }
        pos += n;
    }
}
