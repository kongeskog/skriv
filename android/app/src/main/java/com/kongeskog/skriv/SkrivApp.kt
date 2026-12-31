package com.kongeskog.skriv

import android.app.Application
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences

class SkrivApp : Application() {

    lateinit var prefs: SharedPreferences
        private set

    lateinit var repo: TelephonyRepository
        private set

    override fun onCreate() {
        super.onCreate()
        instance = this
        prefs = getSharedPreferences("skriv_prefs", Context.MODE_PRIVATE)
        repo = TelephonyRepository(this, prefs)
        ensureNotificationChannels()
        if (prefs.getBoolean(KEY_SYNC_ENABLED, false)) {
            startForegroundService(Intent(this, SkrivSyncService::class.java))
        }
    }

    private fun ensureNotificationChannels() {
        val nm = getSystemService(NotificationManager::class.java) ?: return
        val syncChannel = NotificationChannel(
            CHANNEL_SYNC,
            getString(R.string.app_channel_sync_name),
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            setShowBadge(false)
            enableLights(false)
            enableVibration(false)
            description = getString(R.string.app_channel_sync_desc)
        }
        nm.createNotificationChannel(syncChannel)

        // Channel properties are frozen once created: migrate from v1 to v2 so
        // notification lights are enabled while preserving any user-customized settings.
        val legacyMsg = nm.getNotificationChannel(LEGACY_CHANNEL_MESSAGES)
        val msgChannel = NotificationChannel(
            CHANNEL_MESSAGES,
            getString(R.string.app_channel_messages_name),
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = getString(R.string.app_channel_messages_desc)
            if (legacyMsg != null && nm.getNotificationChannel(CHANNEL_MESSAGES) == null) {
                importance = legacyMsg.importance
                setSound(legacyMsg.sound, legacyMsg.audioAttributes)
                enableVibration(legacyMsg.shouldVibrate())
                if (legacyMsg.shouldVibrate()) {
                    legacyMsg.vibrationPattern?.let { vibrationPattern = it }
                }
                lockscreenVisibility = legacyMsg.lockscreenVisibility
                setShowBadge(legacyMsg.canShowBadge())
            }
            enableLights(true)
        }
        nm.createNotificationChannel(msgChannel)
        if (legacyMsg != null) {
            nm.deleteNotificationChannel(LEGACY_CHANNEL_MESSAGES)
        }
    }

    companion object {
        const val CHANNEL_SYNC = "skriv_sync_v1"
        const val CHANNEL_MESSAGES = "skriv_messages_v2"
        private const val LEGACY_CHANNEL_MESSAGES = "skriv_messages_v1"
        const val KEY_SYNC_ENABLED = "desktop_sync_enabled"
        const val KEY_DIRECT_ONLY = "desktop_direct_only"
        const val KEY_NOTIFICATIONS = "notifications_enabled"
        const val KEY_ENTER_SENDS = "enter_sends"
        const val KEY_SIM_ID = "selected_sim_id"

        lateinit var instance: SkrivApp
            private set

        @Volatile
        var activeForegroundThreadId: Long? = null
    }
}
