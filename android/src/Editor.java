package se.kladd.editor;

import android.app.*;
import android.content.*;
import android.content.res.Configuration;
import android.database.Cursor;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.Bundle;
import android.provider.OpenableColumns;
import android.text.*;
import android.util.AtomicFile;
import android.view.*;
import android.widget.*;
import java.io.*;
import java.util.concurrent.Executors;
import java.util.concurrent.ExecutorService;

public final class Editor extends Activity {
    private static final int OPEN = 1, SAVE = 2;
    private static final ExecutorService IO = Executors.newSingleThreadExecutor();
    private LinearLayout root, search;
    private EditText editor, query, replacement;
    private TextView title, status;
    private Uri file;
    private String name;
    private boolean dirty, bom, crlf, busy;
    private int size;
    private AtomicFile draft;
    private Runnable pendingResult;
    private int line = 1, lineStart, previous;


    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private LinearLayout row(LinearLayout parent) {
        LinearLayout row = new LinearLayout(this);
        row.setGravity(Gravity.CENTER_VERTICAL);
        parent.addView(row, -1, -2);
        return row;
    }

    private void fill(LinearLayout parent, View child) {
        parent.addView(child, new LinearLayout.LayoutParams(0, -2, 1));
    }

    private void button(LinearLayout bar, int label, Runnable action) {
        Button b = new Button(this, null, android.R.attr.borderlessButtonStyle);
        b.setAllCaps(false);
        b.setText(label);
        b.setMinWidth(dp(48));
        b.setMinimumWidth(dp(48));
        b.setPadding(dp(10), 0, dp(10), 0);
        b.setOnClickListener(v -> { if (!busy) action.run(); });
        bar.addView(b, -2, dp(48));
    }

    @Override public void onCreate(Bundle state) {
        boolean dark = (getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK)
                == Configuration.UI_MODE_NIGHT_YES;
        setTheme(dark ? android.R.style.Theme_Material_NoActionBar
                      : android.R.style.Theme_Material_Light_NoActionBar);
        super.onCreate(state);
        draft = new AtomicFile(new File(getFilesDir(), "draft"));
        size = getPreferences(0).getInt("size", 17);
        root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(dark ? 0xff191c23 : 0xfff3f5fa);
        root.setOnApplyWindowInsetsListener((v, insets) -> {
            v.setPadding(insets.getSystemWindowInsetLeft(), insets.getSystemWindowInsetTop(),
                    insets.getSystemWindowInsetRight(), insets.getSystemWindowInsetBottom());
            return insets.consumeSystemWindowInsets();
        });
        LinearLayout bar = row(root);
        title = new TextView(this);
        title.setPadding(dp(12), 0, 0, 0);
        title.setTextSize(16);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setSingleLine();
        title.setEllipsize(TextUtils.TruncateAt.END);
        fill(bar, title);
        button(bar, R.string.open, () -> confirm(() -> pick(OPEN)));
        button(bar, R.string.save, () -> {
            if (file == null) pick(SAVE);
            else access(file, SAVE);
        });
        button(bar, R.string.more, () -> menu(bar));

        search = new LinearLayout(this);
        search.setOrientation(LinearLayout.VERTICAL);
        search.setVisibility(View.GONE);
        root.addView(search, -1, -2);
        LinearLayout first = row(search), second = row(search);
        query = field(first, R.string.find);
        replacement = field(second, R.string.replace);
        button(first, R.string.next, () -> find(false));
        button(first, R.string.close, () -> search.setVisibility(View.GONE));
        button(second, R.string.replace, () -> find(true));

        status = new TextView(this);
        editor = new EditText(this) {
            @Override protected void onSelectionChanged(int start, int end) {
                super.onSelectionChanged(start, end);
                if (start < 0 || getText() == null) return;
                CharSequence text = getText();
                if (start < previous) {
                    line = 1;
                    previous = lineStart = 0;
                }
                for (int i = previous; i < start; i++) {
                    if (text.charAt(i) == '\n') { line++; lineStart = i + 1; }
                }
                previous = start;
                status.setText(getString(R.string.status, line, start - lineStart + 1));
            }
        };
        editor.setSaveEnabled(false);
        editor.setGravity(Gravity.TOP | Gravity.START);
        editor.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE
                | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        editor.setTypeface(Typeface.MONOSPACE);
        editor.setTextSize(size);
        editor.setBackgroundColor(dark ? 0xff222630 : 0xffffffff);
        editor.setPadding(dp(16), dp(14), dp(16), dp(14));
        editor.setLineSpacing(0, 1.18f);
        editor.setHint(R.string.hint);
        editor.addTextChangedListener(new TextWatcher() {
            public void beforeTextChanged(CharSequence s, int a, int b, int c) {
                if (a < previous) {
                    previous = lineStart = 0;
                    line = 1;
                }
            }
            public void onTextChanged(CharSequence s, int a, int b, int c) {}
            public void afterTextChanged(Editable s) { dirty = true; updateTitle(); }
        });
        root.addView(editor, new LinearLayout.LayoutParams(-1, 0, 1));
        status.setPadding(dp(16), dp(6), 0, dp(6));
        root.addView(status);
        setContentView(root);
        name = getString(R.string.untitled);
        updateTitle();
        Session session = (Session) getLastNonConfigurationInstance();
        if (session == null) restore();
        else {
            file = session.file;
            name = session.name;
            load(session.text);
            dirty = session.dirty;
            editor.setSelection(session.cursor);
            updateTitle();
        }
    }

    private static class Session {
        Uri file;
        String name;
        Text text;
        boolean dirty;
        int cursor;
    }

    @Override public Object onRetainNonConfigurationInstance() {
        if (busy) return null;
        Session s = new Session();
        s.file = file;
        s.name = name;
        s.text = snapshot();
        s.dirty = dirty;
        s.cursor = Math.max(0, editor.getSelectionStart());
        return s;
    }

    private EditText field(LinearLayout bar, int label) {
        EditText e = new EditText(this);
        e.setSingleLine();
        e.setHint(label);
        fill(bar, e);
        return e;
    }

    private void menu(View anchor) {
        PopupMenu p = new PopupMenu(this, anchor);
        for (int id : new int[]{R.string.create, R.string.save_as, R.string.find,
                R.string.undo, R.string.redo, R.string.larger, R.string.smaller})
            p.getMenu().add(0, id, 0, id);
        p.setOnMenuItemClickListener(item -> {
            int id = item.getItemId();
            if (id == R.string.create) confirm(() -> {
                IO.execute(draft::delete);
                file = null;
                name = getString(R.string.untitled);
                load(new Text("", false, false));
            });
            else if (id == R.string.save_as) pick(SAVE);
            else if (id == R.string.find) {
                search.setVisibility(View.VISIBLE);
                query.requestFocus();
            } else if (id == R.string.undo || id == R.string.redo)
                editor.onTextContextMenuItem(id == R.string.undo ? android.R.id.undo : android.R.id.redo);
            else {
                size = Math.max(12, Math.min(32, size + (id == R.string.larger ? 2 : -2)));
                editor.setTextSize(size);
                getPreferences(0).edit().putInt("size", size).apply();
            }
            return true;
        });
        p.show();
    }

    private void find(boolean replace) {
        String q = query.getText().toString();
        if (q.isEmpty() || busy) return;
        Editable s = editor.getText();
        int a = editor.getSelectionStart(), b = editor.getSelectionEnd();
        if (replace && b > a && q.contentEquals(s.subSequence(a, b))) {
            String r = replacement.getText().toString();
            s.replace(a, b, r);
            b = a + r.length();
        }
        int pos = Text.find(s.toString(), q, b);
        if (pos < 0) toast(R.string.missing);
        else {
            editor.requestFocus();
            editor.setSelection(pos, pos + q.length());
        }
    }

    private void confirm(Runnable action) {
        if (!dirty) { action.run(); return; }
        new AlertDialog.Builder(this).setMessage(R.string.discard)
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(R.string.confirm, (d, i) -> action.run()).show();
    }

    private void pick(int mode) {
        Intent intent = new Intent(mode == OPEN ? Intent.ACTION_OPEN_DOCUMENT : Intent.ACTION_CREATE_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE).setType(mode == OPEN ? "*/*" : "text/plain");
        if (mode == SAVE) intent.putExtra(Intent.EXTRA_TITLE, file == null ? "Kladd.txt" : name);
        startActivityForResult(intent, mode);
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (result == RESULT_OK && data != null && data.getData() != null) {
            if (busy) pendingResult = () -> access(data.getData(), request);
            else access(data.getData(), request);
        }
    }

    private String displayName(Uri uri) {
        String key = OpenableColumns.DISPLAY_NAME;
        try (Cursor c = getContentResolver().query(uri, new String[]{key}, null, null, null)) {
            if (c != null && c.moveToFirst() && c.getString(0) != null) return c.getString(0);
        } catch (RuntimeException ignored) {}
        return getString(R.string.untitled);
    }

    private void lock(boolean value) {
        busy = value;
        editor.setEnabled(!value);
    }

    private void access(Uri uri, int mode) {
        lock(true);
        Text snapshot = snapshot();
        IO.execute(() -> {
            try {
                ContentResolver resolver = getContentResolver();
                Text result;
                if (mode == OPEN) {
                    try (InputStream in = resolver.openInputStream(uri)) { result = Text.read(in); }
                } else {
                    byte[] data = snapshot.bytes();
                    if (data.length > Text.LIMIT) {
                        runOnUiThread(() -> { lock(false); toast(R.string.too_large); });
                        return;
                    }
                    try (OutputStream out = resolver.openOutputStream(uri, "wt")) { out.write(data); }
                    result = snapshot;
                }
                String label = displayName(uri);
                runOnUiThread(() -> {
                    if (isDestroyed()) return;
                    lock(false);
                    IO.execute(draft::delete);
                    file = uri;
                    name = label;
                    if (mode == OPEN) load(result);
                    else {
                        dirty = false;
                        updateTitle();
                        toast(R.string.saved);
                    }
                });
            } catch (IOException | RuntimeException e) {
                runOnUiThread(() -> {
                    lock(false);
                    toast(mode == OPEN ? R.string.read_error : R.string.write_error);
                });
            }
        });
    }

    private void load(Text text) {
        bom = text.bom;
        crlf = text.crlf;
        editor.setText(text.body);
        dirty = false;
        updateTitle();
        search.setVisibility(View.GONE);
    }

    private void updateTitle() { title.setText((dirty ? "• " : "") + name); }
    private void toast(int id) { Toast.makeText(this, id, Toast.LENGTH_SHORT).show(); }
    private Text snapshot() { return new Text(editor.getText().toString(), bom, crlf); }

    private void finishRestore() {
        lock(false);
        if (pendingResult != null) {
            Runnable result = pendingResult;
            pendingResult = null;
            result.run();
        }
    }

    private void restore() {
        lock(true);
        IO.execute(() -> {
            try {
                Text t;
                try (InputStream in = draft.openRead()) { t = Text.read(in, Integer.MAX_VALUE); }
                runOnUiThread(() -> {
                    load(t);
                    dirty = true;
                    updateTitle();
                    toast(R.string.draft);
                    finishRestore();
                });
            } catch (IOException e) { runOnUiThread(this::finishRestore); }
        });
    }

    @Override protected void onPause() {
        super.onPause();
        if (busy && !dirty) return;
        Text t = dirty ? snapshot() : null;
        IO.execute(() -> {
            if (t == null) { draft.delete(); return; }
            FileOutputStream out = null;
            try {
                out = draft.startWrite();
                out.write(t.bytes());
                draft.finishWrite(out);
            } catch (IOException e) { draft.failWrite(out); }
        });
    }
}
