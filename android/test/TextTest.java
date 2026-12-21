package se.kladd.editor;

import java.io.*;
import java.util.Arrays;

public class TextTest {
    public static void main(String[] args) throws IOException {
        for (String s : new String[]{"", "Blå 🦋\n", "\ufeffhej\r\n", "a\r\nb\nc"}) {
            byte[] data = s.getBytes("UTF-8");
            Text t = Text.read(new ByteArrayInputStream(data));
            assert Arrays.equals(data, t.bytes());
            if (t.bom) assert t.crlf && t.body.equals("hej\n");
        }
        for (byte[] invalid : new byte[][]{{0}, {(byte)0xff}, new byte[Text.LIMIT+1]}) {
            try {
                Text.read(new ByteArrayInputStream(invalid));
                throw new AssertionError();
            } catch (IOException expected) {}
        }
        assert Text.find("apa", "a", 1) == 2;
        assert Text.find("apa", "a", 3) == 0;
        assert Text.find("apa", "", 0) == -1;
        assert Text.find("apa", "b", 0) == -1;
    }
}
