package com.github.thewoomy27.neothesia;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.SharedPreferences;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

/** Shows the web client full screen, and keeps the screen on while your hands are on the piano. */
public class MainActivity extends Activity {
    private static final int DEFAULT_PORT = 8700;
    private static final String ADDRESS = "address";

    private SharedPreferences preferences;
    private WebView web;
    private View addressScreen;
    private EditText addressInput;
    private TextView message;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        preferences = getPreferences(MODE_PRIVATE);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);

        web = createWebView();
        addressScreen = createAddressScreen();
        FrameLayout root = new FrameLayout(this);
        root.addView(web);
        root.addView(addressScreen);
        setContentView(root);

        if (Build.VERSION.SDK_INT >= 33) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(0, this::goBack);
        }

        String address = preferences.getString(ADDRESS, null);
        if (address == null) {
            showAddressScreen(null);
        } else {
            addressInput.setText(address);
            open(address);
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    private WebView createWebView() {
        WebView view = new WebView(this);
        view.setBackgroundColor(0xff000000);
        view.setOverScrollMode(View.OVER_SCROLL_NEVER);

        WebSettings settings = view.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        // Piano keys and notes need the real screen width, whatever the font size setting
        settings.setTextZoom(100);

        view.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                // This is not a browser, so never leave the PC's page
                Uri home = Uri.parse(url(preferences.getString(ADDRESS, "")));
                return !home.getAuthority().equals(request.getUrl().getAuthority());
            }

            @Override
            public void onReceivedError(
                    WebView view, WebResourceRequest request, WebResourceError error) {
                if (request.isForMainFrame()) {
                    String address = preferences.getString(ADDRESS, "");
                    showAddressScreen(getString(R.string.no_connection, address));
                }
            }
        });
        return view;
    }

    private View createAddressScreen() {
        TextView title = new TextView(this);
        title.setText(R.string.address_title);
        title.setTextSize(24);

        TextView help = new TextView(this);
        help.setText(R.string.address_help);
        help.setTextSize(16);

        addressInput = new EditText(this);
        addressInput.setHint(R.string.address_hint);
        addressInput.setContentDescription(getString(R.string.address_title));
        addressInput.setSingleLine();
        addressInput.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        addressInput.setImeOptions(EditorInfo.IME_ACTION_GO | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        addressInput.setOnEditorActionListener((view, action, event) -> {
            connect();
            return true;
        });

        message = new TextView(this);
        message.setTextSize(16);
        message.setTextColor(0xffffb4ab);

        Button button = new Button(this);
        button.setText(R.string.connect);
        button.setOnClickListener(view -> connect());

        int padding = dp(24);
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        column.setPadding(padding, padding, padding, padding);
        for (View view : new View[] {title, help, addressInput, message, button}) {
            column.addView(view);
        }

        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(0xff17151b);
        scroll.setFillViewport(true);
        scroll.addView(column, new FrameLayout.LayoutParams(
                Math.min(dp(520), getResources().getDisplayMetrics().widthPixels),
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.CENTER));
        return scroll;
    }

    private void connect() {
        String address = addressInput.getText().toString().trim();
        String host = Uri.parse(url(address)).getHost();
        if (address.isEmpty() || host == null || host.isEmpty()) {
            showAddressScreen(getString(R.string.bad_address));
            return;
        }
        preferences.edit().putString(ADDRESS, address).apply();
        getSystemService(InputMethodManager.class)
                .hideSoftInputFromWindow(addressInput.getWindowToken(), 0);
        open(address);
    }

    private void open(String address) {
        addressScreen.setVisibility(View.GONE);
        web.setVisibility(View.VISIBLE);
        web.loadUrl(url(address));
        hideSystemBars();
    }

    private void showAddressScreen(String text) {
        message.setText(text);
        message.setVisibility(text == null ? View.GONE : View.VISIBLE);
        web.setVisibility(View.GONE);
        addressScreen.setVisibility(View.VISIBLE);
    }

    /** Accepts "192.168.1.20", "192.168.1.20:8700" and "http://192.168.1.20:8700/" */
    private static String url(String address) {
        Uri uri = Uri.parse(address.contains("://") ? address : "http://" + address);
        String host = uri.getHost() == null ? "" : uri.getHost();
        int port = uri.getPort() == -1 ? DEFAULT_PORT : uri.getPort();
        return "http://" + host + ":" + port + "/";
    }

    /** From a song to the songs, then to the address, then out of the app */
    private void goBack() {
        if (addressScreen.getVisibility() == View.VISIBLE) {
            finish();
            return;
        }
        web.evaluateJavascript("window.goBack?.() ?? false", handled -> {
            if (!"true".equals(handled)) {
                // Leaves the session, so the song doesn't wait for this phone
                web.loadUrl("about:blank");
                showAddressScreen(null);
            }
        });
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        goBack();
    }

    @Override
    protected void onPause() {
        web.onPause();
        super.onPause();
    }

    @Override
    protected void onResume() {
        super.onResume();
        web.onResume();
    }

    @Override
    protected void onDestroy() {
        web.destroy();
        super.onDestroy();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) {
            hideSystemBars();
        }
    }

    @SuppressWarnings("deprecation")
    private void hideSystemBars() {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController controller = getWindow().getInsetsController();
            if (controller != null) {
                controller.hide(WindowInsets.Type.systemBars());
                controller.setSystemBarsBehavior(
                        WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            }
        } else {
            getWindow().getDecorView().setSystemUiVisibility(
                    View.SYSTEM_UI_FLAG_FULLSCREEN
                            | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                            | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
        }
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }
}
