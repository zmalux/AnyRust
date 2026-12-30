package io.github.zmalux.anyrust;

import android.app.NativeActivity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.graphics.Rect;
import android.media.projection.MediaProjectionManager;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.provider.Settings;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;

/** Janela do app. O desenho e a lógica ficam no Rust. */
public final class MainActivity extends NativeActivity {
    private static final int REQUEST_CAPTURE = 1;
    private static final int ALERT = 2;

    private InputView input;
    private WifiManager.MulticastLock multicast;
    private WifiManager.WifiLock lowLatency;

    @Override
    protected void onCreate(Bundle state) {
        // Carrega a biblioteca por aqui para os métodos nativos existirem.
        Bridge.insets(0, 0);
        super.onCreate(state);
        input = new InputView(this);
        addContentView(input, new ViewGroup.LayoutParams(1, 1));

        View root = getWindow().getDecorView();
        root.getViewTreeObserver().addOnGlobalLayoutListener(() -> {
            Rect r = new Rect();
            root.getWindowVisibleDisplayFrame(r);
            Bridge.insets(Math.max(0, r.top), Math.max(0, root.getHeight() - r.bottom));
        });

        WifiManager wifi = (WifiManager) getApplicationContext().getSystemService(WIFI_SERVICE);
        if (wifi != null) {
            // Sem isto, o Android descarta a busca pelo ID na rede local.
            multicast = wifi.createMulticastLock("anyrust");
            multicast.acquire();
            // Desliga a economia de energia do Wi-Fi, que soma atraso.
            int mode = Build.VERSION.SDK_INT >= 29
                    ? WifiManager.WIFI_MODE_FULL_LOW_LATENCY
                    : WifiManager.WIFI_MODE_FULL_HIGH_PERF;
            lowLatency = wifi.createWifiLock(mode, "anyrust");
            lowLatency.acquire();
        }
        if (Build.VERSION.SDK_INT >= 33) {
            requestPermissions(new String[] {"android.permission.POST_NOTIFICATIONS"}, 0);
        }
    }

    @Override
    protected void onDestroy() {
        if (multicast != null) {
            multicast.release();
            lowLatency.release();
        }
        super.onDestroy();
    }

    /** Avisa de um pedido de conexão quando o app não está na frente. */
    public void alert(String name) {
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (name == null || hasWindowFocus()) {
            nm.cancel(ALERT);
            return;
        }
        nm.createNotificationChannel(new NotificationChannel(
                "pedidos", "Pedidos de conexão", NotificationManager.IMPORTANCE_HIGH));
        PendingIntent open = PendingIntent.getActivity(this, 0,
                new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
        nm.notify(ALERT, new Notification.Builder(this, "pedidos")
                .setSmallIcon(android.R.drawable.ic_menu_share)
                .setContentTitle(name + " quer ver este aparelho")
                .setContentText("Toque para aceitar ou recusar.")
                .setCategory(Notification.CATEGORY_CALL)
                .setContentIntent(open)
                .setAutoCancel(true)
                .setTimeoutAfter(60_000)
                .build());
    }

    /** Voltar guarda o app sem derrubar a sessão. */
    @Override
    public void onBackPressed() {
        moveTaskToBack(true);
    }

    void keyboard(boolean show) {
        runOnUiThread(() -> {
            InputMethodManager imm =
                    (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
            if (show) {
                input.requestFocus();
                imm.showSoftInput(input, 0);
            } else {
                imm.hideSoftInputFromWindow(input.getWindowToken(), 0);
            }
        });
    }

    /** Durante a sessão, a tela é só da imagem. Deslizar da borda traz as barras de volta. */
    @SuppressWarnings("deprecation") // funciona do Android 8 ao mais novo
    void immersive(boolean on) {
        runOnUiThread(() -> getWindow().getDecorView().setSystemUiVisibility(on
                ? View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                        | View.SYSTEM_UI_FLAG_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                : 0));
    }

    void requestCapture() {
        runOnUiThread(() -> {
            MediaProjectionManager m =
                    (MediaProjectionManager) getSystemService(MEDIA_PROJECTION_SERVICE);
            startActivityForResult(m.createScreenCaptureIntent(), REQUEST_CAPTURE);
        });
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == REQUEST_CAPTURE && result == RESULT_OK && data != null) {
            startForegroundService(new Intent(this, CaptureService.class)
                    .putExtra(CaptureService.RESULT, result)
                    .putExtra(CaptureService.DATA, data));
        }
    }

    /** A versão sem Acessibilidade não traz o serviço de toque. */
    boolean canBeControlled() {
        try {
            Class.forName("io.github.zmalux.anyrust.ControlService");
            return true;
        } catch (ClassNotFoundException e) {
            return false;
        }
    }

    void openControlSettings() {
        runOnUiThread(() -> startActivity(new Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)));
    }

    void copy(String text) {
        runOnUiThread(() -> {
            ClipboardManager c = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
            c.setPrimaryClip(ClipData.newPlainText("AnyRust", text));
        });
    }

    void haptic() {
        Vibrator v = (Vibrator) getSystemService(VIBRATOR_SERVICE);
        if (v != null) {
            v.vibrate(VibrationEffect.createOneShot(18, VibrationEffect.DEFAULT_AMPLITUDE));
        }
    }

    /** Campo invisível que recebe o teclado do celular, com acentos. */
    private static final class InputView extends View {
        InputView(Context c) {
            super(c);
            setFocusable(true);
            setFocusableInTouchMode(true);
        }

        @Override
        public boolean onCheckIsTextEditor() {
            return true;
        }

        @Override
        public InputConnection onCreateInputConnection(EditorInfo info) {
            // Sem sugestões: cada letra chega assim que é digitada.
            info.inputType = InputType.TYPE_CLASS_TEXT
                    | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
                    | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
            info.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN
                    | EditorInfo.IME_FLAG_NO_EXTRACT_UI
                    | EditorInfo.IME_ACTION_NONE;
            return new BaseInputConnection(this, false) {
                @Override
                public boolean commitText(CharSequence text, int cursor) {
                    if ("\n".contentEquals(text)) {
                        Bridge.typed(Bridge.ENTER, "");
                    } else if (text.length() > 0) {
                        Bridge.typed(Bridge.TEXT, text.toString());
                    }
                    return true;
                }

                @Override
                public boolean setComposingText(CharSequence text, int cursor) {
                    // Só o texto confirmado interessa.
                    return true;
                }

                @Override
                public boolean deleteSurroundingText(int before, int after) {
                    for (int i = 0; i < before; i++) {
                        Bridge.typed(Bridge.BACKSPACE, "");
                    }
                    return true;
                }

                @Override
                public boolean performEditorAction(int action) {
                    Bridge.typed(Bridge.ENTER, "");
                    return true;
                }

                @Override
                public boolean sendKeyEvent(KeyEvent e) {
                    if (e.getAction() != KeyEvent.ACTION_DOWN) {
                        return true;
                    }
                    if (e.getKeyCode() == KeyEvent.KEYCODE_DEL) {
                        Bridge.typed(Bridge.BACKSPACE, "");
                    } else if (e.getKeyCode() == KeyEvent.KEYCODE_ENTER) {
                        Bridge.typed(Bridge.ENTER, "");
                    } else if (e.getUnicodeChar() > 0) {
                        Bridge.typed(Bridge.TEXT,
                                new String(Character.toChars(e.getUnicodeChar())));
                    }
                    return true;
                }
            };
        }
    }
}
