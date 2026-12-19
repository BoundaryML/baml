package baml_bridge.internal;

import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;

public final class WireWriter {
    public static final int WIRE_VARINT = 0;
    public static final int WIRE_FIXED64 = 1;
    public static final int WIRE_LEN = 2;

    private final ByteArrayOutputStream out = new ByteArrayOutputStream();

    public void writeTag(int fieldNumber, int wireType) {
        writeVarint(((long) fieldNumber << 3) | wireType);
    }

    public void writeVarint(long value) {
        while (true) {
            if ((value & ~0x7FL) == 0) {
                out.write((int) (value & 0x7F));
                return;
            }
            out.write((int) ((value & 0x7F) | 0x80));
            value >>>= 7;
        }
    }

    public void writeInt64(int fieldNumber, long value) {
        writeTag(fieldNumber, WIRE_VARINT);
        writeVarint(value);
    }

    public void writeBool(int fieldNumber, boolean value) {
        writeTag(fieldNumber, WIRE_VARINT);
        writeVarint(value ? 1L : 0L);
    }

    public void writeDouble(int fieldNumber, double value) {
        writeTag(fieldNumber, WIRE_FIXED64);
        long bits = Double.doubleToRawLongBits(value);
        for (int i = 0; i < 8; i++) {
            out.write((int) (bits & 0xFF));
            bits >>>= 8;
        }
    }

    public void writeString(int fieldNumber, String value) {
        writeLengthDelimited(fieldNumber, value.getBytes(StandardCharsets.UTF_8));
    }

    public void writeBytes(int fieldNumber, byte[] value) {
        writeLengthDelimited(fieldNumber, value);
    }

    public void writeMessage(int fieldNumber, byte[] messageBytes) {
        writeLengthDelimited(fieldNumber, messageBytes);
    }

    public void writeRawBytes(byte[] bytes) {
        out.write(bytes, 0, bytes.length);
    }

    private void writeLengthDelimited(int fieldNumber, byte[] payload) {
        writeTag(fieldNumber, WIRE_LEN);
        writeVarint(payload.length);
        out.write(payload, 0, payload.length);
    }

    public byte[] toByteArray() {
        return out.toByteArray();
    }
}
