package com.minaryhub.kreate;

import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Looper;
import android.provider.OpenableColumns;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.DisplayCutout;
import android.view.KeyEvent;
import android.view.View;
import android.view.WindowInsets;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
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
 *   {@link #nativeImeCommit}) via an invisible {@link EditText} host.
 * - Safe-area insets ({@link #nativeSafeAreaInsets}) so the top title bar and
 *   bottom controls never overlap Android's status bar, camera cutout, or
 *   navigation bar.
 */
public class KreateActivity extends NativeActivity {
    private static final int OPEN = 1;
    private static final int SAVE = 2;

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
    /** Hidden EditText hosting Android's InputConnection for CJK/Korean IME. */
    private EditText imeHost;
    private boolean imeSuppressWatcher;

    private static native void nativeFileArrived(String path);
    private static native void nativeImeCommit(String text);
    private static native void nativeImePreedit(String text);
    private static native void nativeSafeAreaInsets(float left, float top, float right, float bottom);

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
        decor.post(() -> {
            WindowInsets root = decor.getRootWindowInsets();
            if (root != null) {
                dispatchSafeInsets(root);
            } else {
                decor.requestApplyInsets();
            }
        });
    }

    @SuppressWarnings("deprecation")
    private void dispatchSafeInsets(WindowInsets insets) {
        if (insets == null) {
            return;
        }
        float density = getResources().getDisplayMetrics().density;
        if (density <= 0.0f) {
            density = 1.0f;
        }
        int left;
        int top;
        int right;
        int bottom;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Insets sys = insets.getInsets(
                    WindowInsets.Type.systemBars()
                            | WindowInsets.Type.displayCutout()
                            | WindowInsets.Type.ime());
            left = sys.left;
            top = sys.top;
            right = sys.right;
            bottom = sys.bottom;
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
        nativeSafeAreaInsets(
                left / density,
                top / density,
                right / density,
                bottom / density);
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
        imeHost = new EditText(this);
        imeHost.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        imeHost.setImeOptions(EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_ACTION_DONE);
        imeHost.setAlpha(0.0f);
        imeHost.setFocusable(true);
        imeHost.setFocusableInTouchMode(true);
        imeHost.addTextChangedListener(new TextWatcher() {
            @Override
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {}

            @Override
            public void onTextChanged(CharSequence s, int start, int before, int count) {}

            @Override
            public void afterTextChanged(Editable s) {
                if (imeSuppressWatcher) {
                    return;
                }
                int cs = BaseInputConnection.getComposingSpanStart(s);
                int ce = BaseInputConnection.getComposingSpanEnd(s);
                if (cs >= 0 && ce > cs && ce <= s.length()) {
                    // Commit any finalised prefix before the composing span.
                    if (cs > 0) {
                        String committed = s.subSequence(0, cs).toString();
                        imeSuppressWatcher = true;
                        s.delete(0, cs);
                        imeSuppressWatcher = false;
                        nativeImeCommit(committed);
                    }
                    int ncs = BaseInputConnection.getComposingSpanStart(s);
                    int nce = BaseInputConnection.getComposingSpanEnd(s);
                    if (ncs >= 0 && nce > ncs && nce <= s.length()) {
                        nativeImePreedit(s.subSequence(ncs, nce).toString());
                    }
                } else if (s.length() > 0) {
                    String committed = s.toString();
                    imeSuppressWatcher = true;
                    s.clear();
                    imeSuppressWatcher = false;
                    nativeImePreedit("");
                    nativeImeCommit(committed);
                } else {
                    nativeImePreedit("");
                }
            }
        });
        imeHost.setOnEditorActionListener((v, actionId, event) -> {
            if (actionId == EditorInfo.IME_ACTION_DONE
                    || (event != null && event.getKeyCode() == KeyEvent.KEYCODE_ENTER)) {
                Editable text = imeHost.getText();
                if (text != null && text.length() > 0) {
                    String committed = text.toString();
                    imeSuppressWatcher = true;
                    text.clear();
                    imeSuppressWatcher = false;
                    nativeImePreedit("");
                    nativeImeCommit(committed);
                }
                return true;
            }
            return false;
        });
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(1, 1);
        addContentView(imeHost, lp);
    }

    /** Shows or hides Android's soft keyboard anchored to the CJK IME host. */
    public void setImeVisible(boolean show) {
        runOnUiThread(() -> {
            InputMethodManager imm =
                    (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
            if (imm == null || imeHost == null) {
                return;
            }
            if (show) {
                imeHost.requestFocus();
                imm.showSoftInput(imeHost, InputMethodManager.SHOW_IMPLICIT);
            } else {
                imm.hideSoftInputFromWindow(imeHost.getWindowToken(), 0);
                imeHost.clearFocus();
                nativeImePreedit("");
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
