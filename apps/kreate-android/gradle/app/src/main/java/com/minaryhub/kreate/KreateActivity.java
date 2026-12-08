package com.minaryhub.kreate;

import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.graphics.Insets;
import android.graphics.Rect;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Looper;
import android.provider.OpenableColumns;
import android.text.InputType;
import android.view.DisplayCutout;
import android.view.KeyEvent;
import android.view.View;
import android.view.WindowInsets;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import android.widget.FrameLayout;
import android.widget.Toast;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Kreate's activity: the NativeActivity the program runs in, plus the system
 * services a NativeActivity alone cannot reach directly:
 *
 * - SAF file picker ({@link #openDocument}, {@link #createDocument}) with
 *   persistent URI reuse for subsequent saves to the same document.
 * - System clipboard ({@link #getClipboardText}, {@link #setClipboardText}).
 * - Korean/CJK IME composition bridge ({@link #nativeImePreedit},
 *   {@link #nativeImeCommit}, {@link #nativeImeKey}) via a dedicated
 *   {@link BaseInputConnection} host view that never mutates an EditText buffer
 *   mid-composition.
 * - Safe-area insets ({@link #nativeSafeAreaInsets}) and separate soft-keyboard
 *   inset ({@link #nativeImeInset}) so the UI clears system bars and the IME
 *   without resizing the Vulkan swapchain.
 */
public class KreateActivity extends NativeActivity {
    private static final int OPEN = 1;
    private static final int SAVE = 2;

    private static final int IME_KEY_BACKSPACE = 1;
    private static final int IME_KEY_DELETE = 2;
    private static final int IME_KEY_ENTER = 3;
    private static final int IME_KEY_LEFT = 4;
    private static final int IME_KEY_RIGHT = 5;
    private static final int IME_KEY_UP = 6;
    private static final int IME_KEY_DOWN = 7;

    static {
        // Loaded by NativeActivity as well; loading it here is what lets
        // the VM find native callbacks in it.
        System.loadLibrary("kreate_android");
    }

    /** What is being saved, while the person chooses where. */
    private String saving;
    /** Last SAF URI granted for direct re-saving of the same filename. */
    private Uri lastSavedUri;
    private String lastSavedName;
    /** Invisible text-editor View hosting Android's InputConnection. */
    private ImeView imeView;
    private boolean imeWanted;
    private float lastSafeL = -1.0f;
    private float lastSafeT = -1.0f;
    private float lastSafeR = -1.0f;
    private float lastSafeB = -1.0f;
    private float lastImeBottom = -1.0f;

    private static native void nativeFileArrived(String path);
    private static native void nativeImeCommit(String text);
    private static native void nativeImePreedit(String text);
    private static native void nativeImeKey(int keyCode);
    private static native void nativeSafeAreaInsets(float left, float top, float right, float bottom);
    private static native void nativeImeInset(float bottom);

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        if (savedInstanceState != null) {
            saving = savedInstanceState.getString("saving");
            lastSavedName = savedInstanceState.getString("lastSavedName");
            String uriStr = savedInstanceState.getString("lastSavedUri");
            if (uriStr != null) {
                lastSavedUri = Uri.parse(uriStr);
            }
        }
        installImeHost();
        installSafeAreaListener();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus && getWindow() != null) {
            View decor = getWindow().getDecorView();
            if (decor != null) {
                decor.requestApplyInsets();
            }
        }
    }

    private void installSafeAreaListener() {
        if (getWindow() == null) {
            return;
        }
        View decor = getWindow().getDecorView();
        if (decor == null) {
            return;
        }
        decor.setOnApplyWindowInsetsListener((v, insets) -> {
            dispatchSafeInsets(insets);
            return v.onApplyWindowInsets(insets);
        });
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            // Pre-Android 11: WindowInsets.Type.ime() does not exist, so derive
            // soft-keyboard height from the visible display frame instead.
            decor.getViewTreeObserver().addOnGlobalLayoutListener(() -> {
                Rect visible = new Rect();
                decor.getWindowVisibleDisplayFrame(visible);
                int fullH = decor.getRootView().getHeight();
                if (fullH <= 0) {
                    return;
                }
                int kbPx = Math.max(0, fullH - visible.bottom);
                float density = displayDensity();
                float imeDp = kbPx > fullH * 0.15f ? Math.round(kbPx / density) : 0.0f;
                reportImeInset(imeDp);
            });
        }
        decor.post(() -> {
            WindowInsets root = decor.getRootWindowInsets();
            if (root != null) {
                dispatchSafeInsets(root);
            } else {
                decor.requestApplyInsets();
            }
        });
    }

    private float displayDensity() {
        float density = getResources().getDisplayMetrics().density;
        return density > 0.0f ? density : 1.0f;
    }

    private void reportImeInset(float imeDp) {
        float clean = imeDp > 0.0f ? imeDp : 0.0f;
        if (clean != lastImeBottom) {
            lastImeBottom = clean;
            nativeImeInset(clean);
        }
    }

    @SuppressWarnings("deprecation")
    private void dispatchSafeInsets(WindowInsets insets) {
        if (insets == null) {
            return;
        }
        float density = displayDensity();
        int left;
        int top;
        int right;
        int bottom;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Insets sys = insets.getInsets(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            left = sys.left;
            top = sys.top;
            right = sys.right;
            bottom = sys.bottom;
            Insets ime = insets.getInsets(WindowInsets.Type.ime());
            reportImeInset(Math.round(ime.bottom / density));
        } else {
            left = insets.getSystemWindowInsetLeft();
            top = insets.getSystemWindowInsetTop();
            right = insets.getSystemWindowInsetRight();
            bottom = insets.getSystemWindowInsetBottom();
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                DisplayCutout cutout = insets.getDisplayCutout();
                if (cutout != null) {
                    left = Math.max(left, cutout.getSafeInsetLeft());
                    top = Math.max(top, cutout.getSafeInsetTop());
                    right = Math.max(right, cutout.getSafeInsetRight());
                    bottom = Math.max(bottom, cutout.getSafeInsetBottom());
                }
            }
        }
        float safeL = Math.round(left / density);
        float safeT = Math.round(top / density);
        float safeR = Math.round(right / density);
        float safeB = Math.round(bottom / density);
        if (safeL != lastSafeL || safeT != lastSafeT || safeR != lastSafeR || safeB != lastSafeB) {
            lastSafeL = safeL;
            lastSafeT = safeT;
            lastSafeR = safeR;
            lastSafeB = safeB;
            nativeSafeAreaInsets(safeL, safeT, safeR, safeB);
        }
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        outState.putString("saving", saving);
        outState.putString("lastSavedName", lastSavedName);
        if (lastSavedUri != null) {
            outState.putString("lastSavedUri", lastSavedUri.toString());
        }
    }

    private void installImeHost() {
        imeView = new ImeView(this);
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(1, 1);
        addContentView(imeView, lp);
    }

    /**
     * Invisible 1x1 editor View whose {@link InputConnection} forwards
     * preedit, committed text, Backspace, Delete, and Enter directly to Rust
     * without fighting the keyboard over a dummy EditText buffer.
     */
    private final class ImeView extends View {
        private KreateInputConnection activeConnection;

        ImeView(Context context) {
            super(context);
            setAlpha(0.0f);
            setClickable(false);
            setLongClickable(false);
            setFocusable(false);
            setFocusableInTouchMode(false);
        }

        @Override
        public boolean onCheckIsTextEditor() {
            return imeWanted;
        }

        @Override
        public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
            if (!imeWanted) {
                return null;
            }
            outAttrs.inputType =
                    InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
            outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN
                    | EditorInfo.IME_FLAG_NO_EXTRACT_UI
                    | EditorInfo.IME_ACTION_DONE;
            activeConnection = new KreateInputConnection(this);
            return activeConnection;
        }

        @Override
        public boolean onKeyDown(int keyCode, KeyEvent event) {
            if (imeWanted && activeConnection != null && activeConnection.handleKeyDown(event)) {
                return true;
            }
            return super.onKeyDown(keyCode, event);
        }

        void clearComposing() {
            if (activeConnection != null) {
                activeConnection.clearComposingState();
            } else {
                nativeImePreedit("");
            }
        }
    }

    private final class KreateInputConnection extends BaseInputConnection {
        private String composing = "";

        KreateInputConnection(View targetView) {
            super(targetView, false);
        }

        void clearComposingState() {
            if (!composing.isEmpty()) {
                composing = "";
                nativeImePreedit("");
            }
        }

        private void emitCommittedText(String s) {
            if (s.isEmpty()) {
                nativeImePreedit("");
                return;
            }
            if (s.equals("\n") || s.equals("\r") || s.equals("\r\n")) {
                nativeImePreedit("");
                nativeImeKey(IME_KEY_ENTER);
                return;
            }
            if (s.indexOf('\n') >= 0 || s.indexOf('\r') >= 0) {
                String normalized = s.replace("\r\n", "\n").replace('\r', '\n');
                String[] parts = normalized.split("\n", -1);
                for (int i = 0; i < parts.length; i++) {
                    if (!parts[i].isEmpty()) {
                        nativeImeCommit(parts[i]);
                    }
                    if (i + 1 < parts.length) {
                        nativeImeKey(IME_KEY_ENTER);
                    }
                }
                return;
            }
            nativeImeCommit(s);
        }

        @Override
        public boolean setComposingText(CharSequence text, int newCursorPosition) {
            String s = text == null ? "" : text.toString();
            composing = s;
            nativeImePreedit(s);
            return true;
        }

        @Override
        public boolean commitText(CharSequence text, int newCursorPosition) {
            String s = text == null ? "" : text.toString();
            composing = "";
            emitCommittedText(s);
            return true;
        }

        @Override
        public boolean finishComposingText() {
            if (!composing.isEmpty()) {
                String committed = composing;
                composing = "";
                emitCommittedText(committed);
            }
            return true;
        }

        @Override
        public boolean setComposingRegion(int start, int end) {
            return true;
        }

        @Override
        public boolean deleteSurroundingText(int beforeLength, int afterLength) {
            if (beforeLength > 0 && !composing.isEmpty()) {
                composing = "";
                nativeImePreedit("");
            }
            for (int i = 0; i < beforeLength; i++) {
                nativeImeKey(IME_KEY_BACKSPACE);
            }
            for (int i = 0; i < afterLength; i++) {
                nativeImeKey(IME_KEY_DELETE);
            }
            return true;
        }

        @Override
        public boolean deleteSurroundingTextInCodePoints(int beforeLength, int afterLength) {
            return deleteSurroundingText(beforeLength, afterLength);
        }

        @Override
        public boolean performEditorAction(int editorAction) {
            finishComposingText();
            nativeImeKey(IME_KEY_ENTER);
            return true;
        }

        boolean handleKeyDown(KeyEvent event) {
            if (event == null) {
                return false;
            }
            int code = event.getKeyCode();
            if (code == KeyEvent.KEYCODE_DEL) {
                if (!composing.isEmpty()) {
                    composing = "";
                    nativeImePreedit("");
                } else {
                    nativeImeKey(IME_KEY_BACKSPACE);
                }
                return true;
            }
            if (code == KeyEvent.KEYCODE_FORWARD_DEL) {
                nativeImeKey(IME_KEY_DELETE);
                return true;
            }
            if (code == KeyEvent.KEYCODE_ENTER || code == KeyEvent.KEYCODE_NUMPAD_ENTER) {
                finishComposingText();
                nativeImeKey(IME_KEY_ENTER);
                return true;
            }
            if (code == KeyEvent.KEYCODE_DPAD_LEFT) {
                nativeImeKey(IME_KEY_LEFT);
                return true;
            }
            if (code == KeyEvent.KEYCODE_DPAD_RIGHT) {
                nativeImeKey(IME_KEY_RIGHT);
                return true;
            }
            if (code == KeyEvent.KEYCODE_DPAD_UP) {
                nativeImeKey(IME_KEY_UP);
                return true;
            }
            if (code == KeyEvent.KEYCODE_DPAD_DOWN) {
                nativeImeKey(IME_KEY_DOWN);
                return true;
            }
            int unicode = event.getUnicodeChar();
            if (unicode != 0 && !Character.isISOControl(unicode)) {
                composing = "";
                emitCommittedText(new String(Character.toChars(unicode)));
                return true;
            }
            return false;
        }

        @Override
        @SuppressWarnings("deprecation")
        public boolean sendKeyEvent(KeyEvent event) {
            if (event == null) {
                return false;
            }
            int action = event.getAction();
            if (action == KeyEvent.ACTION_DOWN) {
                if (handleKeyDown(event)) {
                    return true;
                }
            } else if (action == KeyEvent.ACTION_UP) {
                int code = event.getKeyCode();
                if (code == KeyEvent.KEYCODE_DEL
                        || code == KeyEvent.KEYCODE_FORWARD_DEL
                        || code == KeyEvent.KEYCODE_ENTER
                        || code == KeyEvent.KEYCODE_NUMPAD_ENTER
                        || code == KeyEvent.KEYCODE_DPAD_LEFT
                        || code == KeyEvent.KEYCODE_DPAD_RIGHT
                        || code == KeyEvent.KEYCODE_DPAD_UP
                        || code == KeyEvent.KEYCODE_DPAD_DOWN
                        || (event.getUnicodeChar() != 0
                                && !Character.isISOControl(event.getUnicodeChar()))) {
                    return true;
                }
            } else if (action == KeyEvent.ACTION_MULTIPLE) {
                String chars = event.getCharacters();
                if (chars != null && !chars.isEmpty()) {
                    composing = "";
                    emitCommittedText(chars);
                    return true;
                }
            }
            return super.sendKeyEvent(event);
        }

        @Override
        public CharSequence getTextBeforeCursor(int n, int flags) {
            if (!composing.isEmpty() && n > 0) {
                int start = Math.max(0, composing.length() - n);
                return composing.substring(start);
            }
            return "";
        }
    }

    /** Shows or hides Android's soft keyboard anchored to the CJK IME host. */
    public void setImeVisible(boolean show) {
        runOnUiThread(() -> {
            imeWanted = show;
            InputMethodManager imm =
                    (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
            if (imm == null || imeView == null) {
                return;
            }
            if (show) {
                imeView.setFocusable(true);
                imeView.setFocusableInTouchMode(true);
                imeView.requestFocus();
                imeView.post(() -> {
                    if (!imeWanted || imeView == null) {
                        return;
                    }
                    if (!imeView.hasFocus()) {
                        imeView.requestFocus();
                    }
                    imm.restartInput(imeView);
                    imm.showSoftInput(imeView, 0);
                });
            } else {
                imeView.clearComposing();
                imm.hideSoftInputFromWindow(imeView.getWindowToken(), 0);
                imeView.clearFocus();
                imeView.setFocusable(false);
                imeView.setFocusableInTouchMode(false);
            }
        });
    }

    /** Reads plain text from Android's system clipboard (safe from native threads). */
    public String getClipboardText() {
        final AtomicReference<String> out = new AtomicReference<>(null);
        Runnable read = () -> {
            ClipboardManager cm =
                    (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm != null && cm.hasPrimaryClip()) {
                ClipData clip = cm.getPrimaryClip();
                if (clip != null && clip.getItemCount() > 0) {
                    CharSequence text = clip.getItemAt(0).coerceToText(this);
                    if (text != null) {
                        out.set(text.toString());
                    }
                }
            }
        };
        if (Looper.myLooper() == Looper.getMainLooper()) {
            read.run();
        } else {
            CountDownLatch latch = new CountDownLatch(1);
            runOnUiThread(() -> {
                try {
                    read.run();
                } finally {
                    latch.countDown();
                }
            });
            try {
                latch.await(1000, TimeUnit.MILLISECONDS);
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
            }
        }
        return out.get();
    }

    /** Writes plain text to Android's system clipboard. */
    public void setClipboardText(String text) {
        runOnUiThread(() -> {
            ClipboardManager cm =
                    (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm != null) {
                cm.setPrimaryClip(ClipData.newPlainText("Kreate", text == null ? "" : text));
            }
        });
    }

    private File documents() {
        File dir = new File(getExternalFilesDir(null), "Documents");
        dir.mkdirs();
        return dir;
    }

    /** The system's picker, for a file to open. */
    public void openDocument() {
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            startActivityForResult(intent, OPEN);
        });
    }

    /**
     * The system's save screen, for a copy of {@code path} under {@code name}.
     * If the same filename was already saved to a persistent SAF URI, writes
     * directly without re-opening the system picker.
     */
    public void createDocument(String path, String name) {
        if (lastSavedUri != null && name != null && name.equals(lastSavedName)) {
            final Uri target = lastSavedUri;
            new Thread(() -> takeOut(path, target)).start();
            return;
        }
        runOnUiThread(() -> {
            saving = path;
            lastSavedName = name;
            Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("application/octet-stream");
            intent.putExtra(Intent.EXTRA_TITLE, name);
            startActivityForResult(intent, SAVE);
        });
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (result != RESULT_OK || data == null || data.getData() == null) {
            return;
        }
        final Uri uri = data.getData();
        try {
            int flags = data.getFlags()
                    & (Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            if (flags != 0) {
                getContentResolver().takePersistableUriPermission(uri, flags);
            }
        } catch (Exception ignored) {
        }
        if (request == OPEN) {
            new Thread(() -> bringIn(uri)).start();
        } else if (request == SAVE && saving != null) {
            final String from = saving;
            saving = null;
            lastSavedUri = uri;
            new Thread(() -> takeOut(from, uri)).start();
        }
    }

    private String nameOf(Uri uri) {
        String name = null;
        try (Cursor c = getContentResolver().query(uri, null, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                int i = c.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (i >= 0) {
                    name = c.getString(i);
                }
            }
        } catch (Exception ignored) {
        }
        if (name == null || name.isEmpty()) {
            name = "opened";
        }
        // A name, not a path.
        return new File(name).getName();
    }

    private static void copy(InputStream in, OutputStream out) throws java.io.IOException {
        byte[] buffer = new byte[1 << 16];
        int n;
        while ((n = in.read(buffer)) > 0) {
            out.write(buffer, 0, n);
        }
    }

    private void bringIn(Uri uri) {
        File to = new File(documents(), nameOf(uri));
        try (InputStream in = getContentResolver().openInputStream(uri);
             OutputStream out = new FileOutputStream(to)) {
            if (in == null) {
                return;
            }
            copy(in, out);
        } catch (Exception e) {
            say("Could not open the file: " + e.getMessage());
            return;
        }
        nativeFileArrived(to.getPath());
    }

    private void takeOut(String from, Uri uri) {
        // Wait briefly if the native writer is still finishing the atomic file write.
        File src = new File(from);
        for (int attempt = 0; attempt < 20 && (!src.exists() || src.length() == 0); attempt++) {
            try {
                Thread.sleep(25);
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
                break;
            }
        }
        try (InputStream in = new FileInputStream(src);
             OutputStream out = getContentResolver().openOutputStream(uri, "wt")) {
            if (out == null) {
                return;
            }
            copy(in, out);
            say("Saved " + src.getName());
        } catch (Exception e) {
            say("Could not save the copy: " + e.getMessage());
        }
    }

    private void say(String text) {
        runOnUiThread(() -> Toast.makeText(this, text, Toast.LENGTH_LONG).show());
    }
}
