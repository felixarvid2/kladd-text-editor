package se.kladd.editor;

import java.io.*;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;

final class Text {
    static final int LIMIT = 2 * 1024 * 1024;
    final String body;
    final boolean bom, crlf;

    Text(String body, boolean bom, boolean crlf) {
        this.body = body;
        this.bom = bom;
        this.crlf = crlf;
    }

    static Text read(InputStream in) throws IOException {
        return read(in, LIMIT);
    }

    static Text read(InputStream in, int limit) throws IOException {
        ByteArrayOutputStream data = new ByteArrayOutputStream();
        byte[] chunk = new byte[8192];
        int n;
        while ((n = in.read(chunk)) != -1) {
            if (data.size() + n > limit) throw new IOException();
            data.write(chunk, 0, n);
        }
        String s = StandardCharsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(data.toByteArray())).toString();
        if (s.indexOf('\0') >= 0) throw new IOException();
        boolean bom = s.startsWith("\ufeff");
        if (bom) s = s.substring(1);
        boolean crlf = s.contains("\r\n") && !s.replace("\r\n", "").contains("\n");
        return new Text(crlf ? s.replace("\r\n", "\n") : s, bom, crlf);
    }

    byte[] bytes() {
        return ((bom ? "\ufeff" : "") + (crlf ? body.replace("\n", "\r\n") : body))
            .getBytes(StandardCharsets.UTF_8);
    }

    static int find(String s, String query, int start) {
        if (query.isEmpty()) return -1;
        int pos = s.indexOf(query, start);
        return pos < 0 ? s.indexOf(query) : pos;
    }
}
