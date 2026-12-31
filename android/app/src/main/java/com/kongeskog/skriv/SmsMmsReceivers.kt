package com.kongeskog.skriv

import android.app.Activity
import android.app.Service
import android.content.BroadcastReceiver
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.IBinder
import android.os.PowerManager
import android.provider.Telephony
import android.util.Log
import java.io.File

class SmsDeliverReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Telephony.Sms.Intents.SMS_DELIVER_ACTION) return
        val messages = Telephony.Sms.Intents.getMessagesFromIntent(intent) ?: return
        if (messages.isEmpty()) return

        val pm = context.getSystemService(PowerManager::class.java)
        val wl = runCatching {
            pm?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "skriv:sms_deliver")?.apply {
                setReferenceCounted(false)
                acquire(10_000L)
            }
        }.getOrNull()

        try {
            val bySender = LinkedHashMap<String, StringBuilder>()
            var timestamp = System.currentTimeMillis()
            val subId = intent.getIntExtra("subscription", -1)
            for (m in messages) {
                val addr = m.displayOriginatingAddress ?: m.originatingAddress ?: context.getString(R.string.app_unknown)
                timestamp = m.timestampMillis.takeIf { it > 0 } ?: timestamp
                bySender.getOrPut(addr) { StringBuilder() }.append(m.messageBody.orEmpty())
            }

            val repo = SkrivApp.instance.repo
            for ((sender, bodyBuf) in bySender) {
                val body = bodyBuf.toString()
                val threadId = repo.getOrCreateThreadId(listOf(sender))
                val vals = ContentValues().apply {
                    put(Telephony.Sms.ADDRESS, sender)
                    put(Telephony.Sms.BODY, body)
                    put(Telephony.Sms.DATE, timestamp)
                    put(Telephony.Sms.READ, 0)
                    put(Telephony.Sms.SEEN, 0)
                    put(Telephony.Sms.TYPE, Telephony.Sms.MESSAGE_TYPE_INBOX)
                    put(Telephony.Sms.THREAD_ID, threadId)
                    if (subId > 0) put(Telephony.Sms.SUBSCRIPTION_ID, subId)
                }
                context.contentResolver.insert(Telephony.Sms.CONTENT_URI, vals)
                repo.postIncomingNotification(threadId, sender, body, timestampMs = timestamp)
            }
            SkrivSyncService.notifyTelephonyChanged()
        } finally {
            runCatching { if (wl?.isHeld == true) wl.release() }
        }
    }
}

class MmsPushReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Telephony.Sms.Intents.WAP_PUSH_DELIVER_ACTION) return
        val pdu = intent.getByteArrayExtra("data") ?: return
        val subId = intent.getIntExtra("subscription", -1)
        val pending = goAsync()
        val pm = context.getSystemService(PowerManager::class.java)
        val wl = runCatching {
            pm?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "skriv:mms_push")?.apply {
                setReferenceCounted(false)
                acquire(15_000L)
            }
        }.getOrNull()
        Thread {
            try {
                SkrivApp.instance.repo.handleIncomingWapPush(pdu, subId)
            } finally {
                runCatching { if (wl?.isHeld == true) wl.release() }
                pending.finish()
            }
        }.start()
    }
}

class MmsDownloadReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != ACTION_MMS_DOWNLOADED) return
        val path = intent.getStringExtra("pdu_path") ?: return
        val txId = intent.getStringExtra("tx_id")
        val subId = intent.getIntExtra("sub_id", -1)
        val ok = resultCode == Activity.RESULT_OK
        val pending = goAsync()
        val pm = context.getSystemService(PowerManager::class.java)
        val wl = runCatching {
            pm?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "skriv:mms_download")?.apply {
                setReferenceCounted(false)
                acquire(15_000L)
            }
        }.getOrNull()
        Thread {
            try {
                val file = File(path)
                if (ok && file.exists()) {
                    SkrivApp.instance.repo.handleDownloadedMmsPdu(file, txId, subId)
                    SkrivSyncService.notifyTelephonyChanged()
                } else {
                    file.delete()
                    Log.w("SkrivMms", "MMS download failed: resultCode=$resultCode")
                }
            } finally {
                runCatching { if (wl?.isHeld == true) wl.release() }
                pending.finish()
            }
        }.start()
    }

    companion object {
        const val ACTION_MMS_DOWNLOADED = "com.kongeskog.skriv.MMS_DOWNLOADED"
    }
}

class SmsStatusReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val msgId = intent.getStringExtra("msg_id") ?: return
        val clientMsgId = intent.getStringExtra("client_msg_id")
        val ok = resultCode == Activity.RESULT_OK
        when (intent.action) {
            ACTION_SENT -> {
                intent.getStringExtra("sms_uri")?.let { uriStr ->
                    val vals = ContentValues().apply {
                        put(
                            Telephony.Sms.TYPE,
                            if (ok) Telephony.Sms.MESSAGE_TYPE_SENT else Telephony.Sms.MESSAGE_TYPE_FAILED,
                        )
                    }
                    runCatching { context.contentResolver.update(Uri.parse(uriStr), vals, null, null) }
                }
                SkrivSyncService.notifyStatusChanged(
                    msgId = msgId,
                    clientMsgId = clientMsgId,
                    status = if (ok) 1 else 3,
                    error = if (ok) null else "Carrier send error ($resultCode)",
                )
            }
            ACTION_DELIVERED -> {
                if (ok) {
                    intent.getStringExtra("sms_uri")?.let { uriStr ->
                        val vals = ContentValues().apply {
                            put(Telephony.Sms.STATUS, Telephony.Sms.STATUS_COMPLETE)
                        }
                        runCatching { context.contentResolver.update(Uri.parse(uriStr), vals, null, null) }
                    }
                    SkrivSyncService.notifyStatusChanged(msgId, clientMsgId, 2, null)
                }
            }
            ACTION_MMS_SENT -> {
                intent.getStringExtra("pdu_path")?.let { runCatching { File(it).delete() } }
                val mmsId = intent.getLongExtra("mms_id", 0L)
                if (mmsId > 0L) {
                    val vals = ContentValues().apply {
                        put(
                            Telephony.Mms.MESSAGE_BOX,
                            if (ok) Telephony.Mms.MESSAGE_BOX_SENT else Telephony.Mms.MESSAGE_BOX_FAILED,
                        )
                    }
                    runCatching {
                        context.contentResolver.update(
                            Uri.withAppendedPath(Telephony.Mms.CONTENT_URI, mmsId.toString()),
                            vals,
                            null,
                            null,
                        )
                    }
                }
                SkrivSyncService.notifyStatusChanged(
                    msgId = msgId,
                    clientMsgId = clientMsgId,
                    status = if (ok) 1 else 3,
                    error = if (ok) null else "Carrier MMS send error ($resultCode)",
                )
            }
        }
        SkrivSyncService.notifyTelephonyChanged()
    }

    companion object {
        const val ACTION_SENT = "com.kongeskog.skriv.SMS_SENT"
        const val ACTION_DELIVERED = "com.kongeskog.skriv.SMS_DELIVERED"
        const val ACTION_MMS_SENT = "com.kongeskog.skriv.MMS_SENT"
    }
}

class HeadlessSmsSendService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == "android.intent.action.RESPOND_VIA_MESSAGE") {
            val recipient = intent.data?.schemeSpecificPart?.trim().orEmpty()
            val body = intent.getStringExtra(Intent.EXTRA_TEXT)?.trim().orEmpty()
            if (recipient.isNotEmpty() && body.isNotEmpty()) {
                runCatching { SkrivApp.instance.repo.sendSms(listOf(recipient), body) }
                SkrivSyncService.notifyTelephonyChanged()
            }
        }
        stopSelf(startId)
        return START_NOT_STICKY
    }
}

class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val action = intent.action
        if (action != Intent.ACTION_BOOT_COMPLETED && action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        if (SkrivApp.instance.prefs.getBoolean(SkrivApp.KEY_SYNC_ENABLED, false)) {
            runCatching {
                context.startForegroundService(Intent(context, SkrivSyncService::class.java))
            }
        }
    }
}
