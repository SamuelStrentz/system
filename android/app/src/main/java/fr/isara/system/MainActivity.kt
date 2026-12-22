package fr.isara.system

import android.os.Bundle
import android.view.WindowManager
import androidx.activity.OnBackPressedCallback
import com.getcapacitor.BridgeActivity

class MainActivity : BridgeActivity() {
    override fun onCreate(etat: Bundle?) {
        // Ni capture d'écran, ni aperçu dans la liste des applis récentes.
        window.setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE)
        registerPlugin(SystemPlugin::class.java)
        super.onCreate(etat)
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                bridge.webView.evaluateJavascript("window.retour ? window.retour() : false") { gere ->
                    if (gere != "true") moveTaskToBack(true)
                }
            }
        })
    }
}
