package io.github.zmalux.anyrust;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.GestureDescription;
import android.accessibilityservice.GestureDescription.StrokeDescription;
import android.accessibilityservice.InputMethod;
import android.content.Intent;
import android.graphics.Path;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.util.DisplayMetrics;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import java.util.ArrayDeque;

/** Toca, desliza e digita a pedido do Rust, durante uma sessão. */
public final class ControlService extends AccessibilityService {
    static final int DOWN = 0;
    static final int MOVE = 1;
    static final int UP = 2;
    /** Curto para o dedo remoto andar junto com o de verdade. */
    private static final long SEGMENT_MS = 16;

    private final Handler main = new Handler(Looper.getMainLooper());
    private final ArrayDeque<float[]> queue = new ArrayDeque<>();
    private StrokeDescription stroke;
    private float lastX;
    private float lastY;
    private boolean busy;

    @Override
    protected void onServiceConnected() {
        Bridge.control(this);
    }

    @Override
    public boolean onUnbind(Intent intent) {
        Bridge.control(null);
        return super.onUnbind(intent);
    }

    @Override
    public void onDestroy() {
        Bridge.control(null);
        super.onDestroy();
    }

    @Override
    public void onAccessibilityEvent(AccessibilityEvent e) {}

    @Override
    public void onInterrupt() {}

    void touch(int phase, float x, float y) {
        main.post(() -> {
            queue.add(new float[] {phase, x, y});
            pump();
        });
    }

    /**
     * Um gesto do Android precisa de começo, meio e fim. Para o toque ser ao
     * vivo, ele é mandado em pedaços, cada um continuando o anterior.
     */
    private void pump() {
        while (!busy && !queue.isEmpty()) {
            float[] e = queue.poll();
            Path path = new Path();
            if (stroke == null) {
                if (e[0] != DOWN) {
                    continue;
                }
                path.moveTo(e[1], e[2]);
                stroke = new StrokeDescription(path, 0, 1, true);
            } else {
                path.moveTo(lastX, lastY);
                // Junta os movimentos acumulados num pedaço só.
                while (e[0] == MOVE) {
                    path.lineTo(e[1], e[2]);
                    if (queue.isEmpty()) {
                        break;
                    }
                    lastX = e[1];
                    lastY = e[2];
                    e = queue.poll();
                }
                path.lineTo(e[1], e[2]);
                stroke = stroke.continueStroke(path, 0, SEGMENT_MS, e[0] != UP);
            }
            lastX = e[1];
            lastY = e[2];
            send(e[0] == UP);
        }
    }

    private void send(boolean last) {
        busy = dispatchGesture(
                new GestureDescription.Builder().addStroke(stroke).build(),
                new GestureResultCallback() {
                    @Override
                    public void onCompleted(GestureDescription g) {
                        busy = false;
                        pump();
                    }

                    @Override
                    public void onCancelled(GestureDescription g) {
                        // A pessoa tocou na tela: o dedo dela tem prioridade.
                        busy = false;
                        stroke = null;
                        pump();
                    }
                }, main);
        if (last || !busy) {
            stroke = null;
        }
    }

    /** Roda do mouse: um deslize curto a partir do cursor. */
    void swipe(float x, float y, float dx, float dy) {
        main.post(() -> {
            if (stroke != null || busy) {
                return;
            }
            DisplayMetrics m = getResources().getDisplayMetrics();
            Path p = new Path();
            p.moveTo(x, y);
            p.lineTo(clamp(x + dx, m.widthPixels), clamp(y + dy, m.heightPixels));
            stroke = new StrokeDescription(p, 0, 90);
            send(true);
        });
    }

    private static float clamp(float v, int max) {
        return Math.max(1, Math.min(v, max - 2));
    }

    void nav(int action) {
        main.post(() -> performGlobalAction(action));
    }

    void text(String t) {
        main.post(() -> {
            if (Build.VERSION.SDK_INT >= 33) {
                InputMethod.AccessibilityInputConnection c = connection();
                if (c != null) {
                    c.commitText(t, 1, null);
                    return;
                }
            }
            edit(t, 0);
        });
    }

    void key(int code, int meta) {
        main.post(() -> {
            if (Build.VERSION.SDK_INT >= 33) {
                InputMethod.AccessibilityInputConnection c = connection();
                if (c != null) {
                    long now = android.os.SystemClock.uptimeMillis();
                    for (int action : new int[] {KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP}) {
                        c.sendKeyEvent(new KeyEvent(now, now, action, code, 0, meta,
                                KeyCharacterMap.VIRTUAL_KEYBOARD, 0));
                    }
                    return;
                }
            }
            if (code == KeyEvent.KEYCODE_DEL) {
                edit("", 1);
            } else if (code == KeyEvent.KEYCODE_ENTER) {
                enter();
            }
        });
    }

    private InputMethod.AccessibilityInputConnection connection() {
        InputMethod m = getInputMethod();
        return m == null ? null : m.getCurrentInputConnection();
    }

    private AccessibilityNodeInfo focused() {
        AccessibilityNodeInfo root = getRootInActiveWindow();
        return root == null ? null : root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
    }

    private void enter() {
        AccessibilityNodeInfo n = focused();
        if (n != null && n.isMultiLine()) {
            edit("\n", 0);
        } else if (n != null && Build.VERSION.SDK_INT >= 30) {
            n.performAction(
                    AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.getId());
        }
    }

    /** Antes do Android 13, digitar é trocar o texto inteiro do campo. */
    private void edit(String insert, int back) {
        AccessibilityNodeInfo n = focused();
        if (n == null || !n.isEditable()) {
            return;
        }
        boolean hint = Build.VERSION.SDK_INT >= 26 && n.isShowingHintText();
        String old = n.getText() == null || hint ? "" : n.getText().toString();
        int start = n.getTextSelectionStart();
        int end = n.getTextSelectionEnd();
        if (start < 0 || end < 0 || start > old.length() || end > old.length()) {
            start = end = old.length();
        }
        int from = Math.min(start, end);
        int to = Math.max(start, end);
        if (from == to && back > 0 && from > 0) {
            from = old.offsetByCodePoints(from, -1);
        }
        Bundle args = new Bundle();
        args.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE,
                old.substring(0, from) + insert + old.substring(to));
        n.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args);
        Bundle cursor = new Bundle();
        int at = from + insert.length();
        cursor.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, at);
        cursor.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, at);
        n.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, cursor);
    }
}
