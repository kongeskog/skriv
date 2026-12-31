package com.kongeskog.skriv

import android.app.Notification
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.IntentFilter
import android.database.ContentObserver
import android.net.ConnectivityManager
import android.net.Network
import android.net.Uri
import android.os.BatteryManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.util.Log
import androidx.core.app.NotificationCompat
import com.kongeskog.skriv.ffi.FfiAttachmentData
import com.kongeskog.skriv.ffi.FfiDraftAttachment
import com.kongeskog.skriv.ffi.FfiInlineAttachment
import com.kongeskog.skriv.ffi.FfiPairingSession
import com.kongeskog.skriv.ffi.FfiPhoneCallback
import com.kongeskog.skriv.ffi.FfiPhoneStatus
import com.kongeskog.skriv.ffi.FfiSendResult
import com.kongeskog.skriv.ffi.FfiThreadFlags
import com.kongeskog.skriv.ffi.SkrivNode
import com.kongeskog.skriv.ui.UiDraftAttachment
import com.kongeskog.skriv.ui.UiPairedPeer
import com.kongeskog.skriv.ui.UiSyncState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import java.io.File

/**
 * DuraSpeed-resistant silent foreground service hosting Skriv's Rust Iroh 1.7 sync server.
 */
class SkrivSyncService : Service() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var node: SkrivNode? = null
    private var observer: ContentObserver? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var burstWakeLock: PowerManager.WakeLock? = null
    private val mainHandler = Handler(Looper.getMainLooper())
    private var debouncePending = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        activeService = this
        burstWakeLock = runCatching {
            getSystemService(PowerManager::class.java)
                ?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "skriv:sync_burst")
                ?.apply { setReferenceCounted(false) }
        }.getOrNull()
        startForeground(NOTIF_ID, buildForegroundNotification(0))
        startIrohNode()
        registerTelephonyObserver()
        registerNetworkWatcher()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_BEGIN_PAIRING) {
            scope.launch {
                // Wait briefly if node is still booting
                repeat(40) {
                    if (node != null && syncStateFlow.value.running) return@repeat
                    delay(100L)
                }
                beginPairing(180L)
            }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        observer?.let { contentResolver.unregisterContentObserver(it) }
        observer = null
        networkCallback?.let { cb ->
            runCatching { getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(cb) }
        }
        networkCallback = null
        runCatching { if (burstWakeLock?.isHeld == true) burstWakeLock?.release() }
        burstWakeLock = null
        val n = node
        node = null
        scope.launch {
            runCatching {
                n?.stopSync()
                n?.close()
            }
        }
        scope.cancel()
        if (activeService === this) activeService = null
        refreshUiSyncState(running = false)
        super.onDestroy()
    }

    private fun startIrohNode() {
        scope.launch {
            runCatching {
                val dataDir = File(filesDir, "skriv-sync").apply { mkdirs() }.absolutePath
                val model = Build.MODEL?.ifBlank { "Mudita Kompakt" } ?: "Mudita Kompakt"
                val callback = object : FfiPhoneCallback {
                    override fun onSendSms(
                        clientMsgId: String,
                        recipients: List<String>,
                        body: String,
                        subscriptionId: Int,
                    ): FfiSendResult = runCatching {
                        val (msgId, threadId, status) = SkrivApp.instance.repo.sendSms(
                            recipients = recipients,
                            body = body,
                            subscriptionId = subscriptionId,
                            clientMsgId = clientMsgId,
                        )
                        scheduleSnapshotPush()
                        FfiSendResult(true, msgId, threadId, status, null)
                    }.getOrElse { e ->
                        FfiSendResult(false, "", 0L, 3, e.message ?: "SMS send failed")
                    }

                    override fun onSendMms(
                        clientMsgId: String,
                        recipients: List<String>,
                        body: String,
                        attachments: List<FfiInlineAttachment>,
                        subscriptionId: Int,
                    ): FfiSendResult = runCatching {
                        val (msgId, threadId, status) = SkrivApp.instance.repo.sendMms(
                            recipients = recipients,
                            body = body,
                            attachments = attachments,
                            subscriptionId = subscriptionId,
                            clientMsgId = clientMsgId,
                        )
                        scheduleSnapshotPush()
                        FfiSendResult(true, msgId, threadId, status, null)
                    }.getOrElse { e ->
                        FfiSendResult(false, "", 0L, 3, e.message ?: "MMS send failed")
                    }

                    override fun onGetAttachment(partId: String): FfiAttachmentData {
                        val repo = SkrivApp.instance.repo
                        val bytes = repo.readMmsPartBytes(partId)
                            ?: return FfiAttachmentData(false, "", null, ByteArray(0))
                        val meta = repo.readMmsPartMeta(partId)
                        return FfiAttachmentData(
                            found = true,
                            mimeType = meta?.first ?: "application/octet-stream",
                            filename = meta?.second,
                            data = bytes,
                        )
                    }

                    override fun onMarkRead(threadId: Long, readUpToMs: Long): Boolean {
                        val ok = if (readUpToMs <= 0L) {
                            SkrivApp.instance.repo.markThreadUnread(threadId)
                        } else {
                            SkrivApp.instance.repo.markThreadRead(threadId)
                        }
                        uiRefreshTick.value += 1
                        return ok
                    }

                    override fun onUpdateThreadFlags(threadId: Long, flags: FfiThreadFlags): Boolean {
                        SkrivApp.instance.repo.saveLocalFlags(threadId, flags)
                        uiRefreshTick.value += 1
                        return true
                    }

                    override fun onDeleteMessage(msgId: String): Boolean {
                        val ok = SkrivApp.instance.repo.deleteMessage(msgId)
                        uiRefreshTick.value += 1
                        return ok
                    }

                    override fun onDeleteThread(threadId: Long): Boolean {
                        val ok = SkrivApp.instance.repo.deleteThread(threadId)
                        uiRefreshTick.value += 1
                        return ok
                    }

                    override fun onRequestResync() {
                        scheduleSnapshotPush()
                    }

                    override fun onPeersChanged() {
                        scope.launch {
                            refreshUiSyncState(running = true)
                        }
                    }

                    override fun onConnectionChanged(connectedCount: Int) {
                        scope.launch {
                            refreshUiSyncState(
                                running = true,
                                clearNotice = connectedCount > 0,
                            )
                            val nm = getSystemService(android.app.NotificationManager::class.java)
                            nm?.notify(NOTIF_ID, buildForegroundNotification(connectedCount))
                            if (connectedCount > 0) {
                                pushSnapshotNow()
                                pushBatteryStatus()
                            }
                        }
                    }

                    override fun onDraftChanged(
                        threadId: Long,
                        text: String,
                        attachments: List<FfiDraftAttachment>,
                    ) {
                        scope.launch {
                            val cur = draftsFlow.value
                            if (cur[threadId] != text) {
                                draftsFlow.value = cur + (threadId to text)
                            }
                            val uiAtts = attachments.map {
                                UiDraftAttachment(it.id, it.mimeType, it.filename, it.sizeBytes)
                            }
                            if (draftAttachmentsFlow.value[threadId] != uiAtts) {
                                draftAttachmentsFlow.value = draftAttachmentsFlow.value + (threadId to uiAtts)
                            }
                        }
                    }
                }

                val created = SkrivNode(dataDir, model, null, callback)
                node = created
                val directOnly = SkrivApp.instance.prefs.getBoolean(SkrivApp.KEY_DIRECT_ONLY, false)
                created.startSyncWithMode(directOnly)
                pushSnapshotNow()
                loadAllDraftsInternal(created)
                pushBatteryStatus()
                refreshUiSyncState(running = true)
            }.onFailure { e ->
                Log.e(TAG, "Failed to start SkrivNode", e)
                refreshUiSyncState(running = false)
            }
        }
    }

    private fun registerTelephonyObserver() {
        val obs = object : ContentObserver(mainHandler) {
            override fun onChange(selfChange: Boolean, uri: Uri?) {
                scheduleSnapshotPush()
                uiRefreshTick.value += 1
            }
        }
        observer = obs
        runCatching {
            contentResolver.registerContentObserver(
                Uri.parse("content://mms-sms/"),
                true,
                obs,
            )
        }
    }

    private fun registerNetworkWatcher() {
        val cm = getSystemService(ConnectivityManager::class.java) ?: return
        val cb = object : ConnectivityManager.NetworkCallback() {
            private var seenFirst = false
            override fun onAvailable(network: Network) {
                if (seenFirst) {
                    scheduleSnapshotPush()
                    scope.launch { pushBatteryStatus() }
                } else {
                    seenFirst = true
                }
            }
            override fun onLost(network: Network) {
                refreshUiSyncState(running = node != null)
            }
        }
        runCatching {
            cm.registerDefaultNetworkCallback(cb)
            networkCallback = cb
        }.onFailure { e ->
            Log.w(TAG, "Could not register network callback: ${e.javaClass.simpleName}")
        }
    }

    private fun scheduleSnapshotPush() {
        if (debouncePending) return
        debouncePending = true
        mainHandler.postDelayed(
            {
                debouncePending = false
                scope.launch { pushSnapshotNow() }
            },
            350L,
        )
    }

    private fun pushSnapshotNow() {
        val n = node ?: return
        val repo = SkrivApp.instance.repo
        if (!repo.hasSmsPermissions()) return
        runCatching { burstWakeLock?.acquire(8_000L) }
        try {
            runCatching {
                repo.failStaleOutboxMessages()
                val (threads, messages, contacts) = repo.buildFfiSnapshot()
                n.publishSnapshot(threads, messages, contacts)
            }.onFailure { e ->
                Log.w(TAG, "Snapshot publish failed", e)
            }
        } finally {
            runCatching { if (burstWakeLock?.isHeld == true) burstWakeLock?.release() }
        }
    }

    private fun pushBatteryStatus() {
        val n = node ?: return
        val intent = registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        val level = intent?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
        val scale = intent?.getIntExtra(BatteryManager.EXTRA_SCALE, 100) ?: 100
        val pct = if (level >= 0 && scale > 0) (level * 100) / scale else null
        val status = intent?.getIntExtra(BatteryManager.EXTRA_STATUS, -1) ?: -1
        val charging = status == BatteryManager.BATTERY_STATUS_CHARGING ||
            status == BatteryManager.BATTERY_STATUS_FULL
        runCatching {
            n.updatePhoneStatus(
                FfiPhoneStatus(
                    phoneName = Build.MODEL ?: "Mudita Kompakt",
                    myNumber = null,
                    batteryPct = pct,
                    charging = charging,
                    networkType = null,
                ),
            )
        }
    }

    fun beginPairing(ttlSecs: Long = 180L) {
        scope.launch {
            val n = node ?: return@launch
            val ticketFile = File(filesDir, "skriv-sync/active_pairing.txt")
            runCatching {
                val session: FfiPairingSession = n.beginPairing(ttlSecs)
                runCatching { ticketFile.writeText(session.ticket) }
                syncStateFlow.value = syncStateFlow.value.copy(
                    pairingTicket = session.ticket,
                    pairingSecondsLeft = ttlSecs.toInt(),
                )
                var remaining = ttlSecs.toInt()
                while (remaining > 0 && syncStateFlow.value.pairingTicket == session.ticket) {
                    delay(1000L)
                    remaining -= 1
                    val cur = n.getSyncStatus()
                    if (!cur.pairingActive) {
                        runCatching { ticketFile.delete() }
                        refreshUiSyncState(running = cur.running, clearPairing = true)
                        return@launch
                    }
                    syncStateFlow.value = syncStateFlow.value.copy(pairingSecondsLeft = remaining)
                }
                runCatching { ticketFile.delete() }
                refreshUiSyncState(running = true, clearPairing = true)
            }
        }
    }

    fun cancelPairing() {
        scope.launch {
            node?.cancelPairing()
            runCatching { File(filesDir, "skriv-sync/active_pairing.txt").delete() }
            refreshUiSyncState(running = node != null, clearPairing = true)
        }
    }

    fun pairWithDesktop(ticket: String) {
        scope.launch {
            val n = node ?: return@launch
            syncStateFlow.value = syncStateFlow.value.copy(statusNotice = getString(R.string.app_connecting_to_desktop))
            runCatching { n.pairWithDesktop(ticket) }
                .onSuccess { desktopName ->
                    refreshUiSyncState(
                        running = true,
                        clearPairing = true,
                        notice = getString(R.string.app_paired_with_desktop, desktopName),
                    )
                    pushSnapshotNow()
                }
                .onFailure { e ->
                    refreshUiSyncState(
                        running = true,
                        notice = getString(R.string.app_pairing_failed, e.message ?: getString(R.string.app_unknown_error)),
                    )
                }
        }
    }

    fun revokePeer(endpointId: String) {
        scope.launch {
            runCatching { node?.revokePeer(endpointId) }
            refreshUiSyncState(running = node != null)
        }
    }

    fun setDirectOnly(enabled: Boolean) {
        SkrivApp.instance.prefs.edit().putBoolean(SkrivApp.KEY_DIRECT_ONLY, enabled).apply()
        scope.launch {
            runCatching { node?.setDirectOnly(enabled) }
            refreshUiSyncState(running = node != null)
        }
    }

    private fun refreshUiSyncState(
        running: Boolean,
        clearPairing: Boolean = false,
        notice: String? = null,
        clearNotice: Boolean = false,
    ) {
        val enabled = SkrivApp.instance.prefs.getBoolean(SkrivApp.KEY_SYNC_ENABLED, false)
        val directOnlyPref = SkrivApp.instance.prefs.getBoolean(SkrivApp.KEY_DIRECT_ONLY, false)
        val n = node
        val st = runCatching { n?.getSyncStatus() }.getOrNull()
        val peers = runCatching { n?.listPairedPeers().orEmpty() }.getOrDefault(emptyList()).map {
            UiPairedPeer(
                endpointId = it.endpointId,
                name = it.name,
                lastSeenLabel = PhoneUtils.formatShortTime(it.lastSeenMs),
            )
        }
        val prev = syncStateFlow.value
        syncStateFlow.value = UiSyncState(
            enabled = enabled,
            running = running && (st?.running == true),
            endpointId = st?.endpointId.orEmpty(),
            connectedCount = st?.connectedPeers ?: 0,
            directPeers = st?.directPeers ?: 0,
            directOnly = st?.directOnly ?: directOnlyPref,
            pairingTicket = if (clearPairing || st?.pairingActive != true) null else prev.pairingTicket,
            pairingSecondsLeft = if (clearPairing || st?.pairingActive != true) 0 else prev.pairingSecondsLeft,
            statusNotice = when {
                notice != null -> notice
                clearNotice -> null
                else -> prev.statusNotice
            },
            peers = peers,
        )
    }

    private fun buildForegroundNotification(connectedCount: Int): Notification {
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val text = if (connectedCount > 0) {
            getString(R.string.app_notif_sync_connected, connectedCount)
        } else {
            getString(R.string.app_notif_sync_listening)
        }
        return NotificationCompat.Builder(this, SkrivApp.CHANNEL_SYNC)
            .setSmallIcon(R.drawable.ic_notif_skriv)
            .setContentTitle(getString(R.string.app_notif_sync_title))
            .setContentText(text)
            .setOngoing(true)
            .setSilent(true)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setContentIntent(open)
            .build()
    }

    companion object {
        private const val TAG = "SkrivSyncService"
        private const val NOTIF_ID = 4101
        const val ACTION_BEGIN_PAIRING = "com.kongeskog.skriv.ACTION_BEGIN_PAIRING"

        @Volatile
        var activeService: SkrivSyncService? = null
            private set

        val syncStateFlow = MutableStateFlow(
            UiSyncState(
                enabled = false,
                running = false,
                endpointId = "",
                connectedCount = 0,
            ),
        )
        val uiRefreshTick = MutableStateFlow(0L)
        val draftsFlow = MutableStateFlow<Map<Long, String>>(emptyMap())
        val draftAttachmentsFlow = MutableStateFlow<Map<Long, List<UiDraftAttachment>>>(emptyMap())

        fun updateLocalDraft(threadId: Long, text: String) {
            draftsFlow.value = draftsFlow.value + (threadId to text)
            val svc = activeService ?: return
            svc.scope.launch {
                runCatching {
                    val merged = svc.node?.updateDraft(threadId, text)
                    if (merged != null && merged != draftsFlow.value[threadId]) {
                        draftsFlow.value = draftsFlow.value + (threadId to merged)
                    }
                }
            }
        }

        fun addDraftAttachment(threadId: Long, mimeType: String, filename: String, data: ByteArray) {
            val svc = activeService
            if (svc == null) {
                val localId = "local-${System.currentTimeMillis()}"
                val item = UiDraftAttachment(localId, mimeType, filename, data.size.toLong())
                localDraftBlobs[localId] = FfiInlineAttachment(mimeType, filename, data)
                val cur = draftAttachmentsFlow.value[threadId].orEmpty()
                draftAttachmentsFlow.value = draftAttachmentsFlow.value + (threadId to (cur + item))
                return
            }
            svc.scope.launch {
                runCatching {
                    val added = svc.node?.addDraftAttachment(threadId, mimeType, filename, data)
                        ?: return@runCatching
                    val state = svc.node?.getDraftState(threadId)
                    val list = state?.attachments?.map {
                        UiDraftAttachment(it.id, it.mimeType, it.filename, it.sizeBytes)
                    } ?: (draftAttachmentsFlow.value[threadId].orEmpty() + UiDraftAttachment(
                        added.id,
                        added.mimeType,
                        added.filename,
                        added.sizeBytes,
                    ))
                    draftAttachmentsFlow.value = draftAttachmentsFlow.value + (threadId to list)
                }
            }
        }

        fun removeDraftAttachment(threadId: Long, attId: String) {
            localDraftBlobs.remove(attId)
            val cur = draftAttachmentsFlow.value[threadId].orEmpty().filterNot { it.id == attId }
            draftAttachmentsFlow.value = draftAttachmentsFlow.value + (threadId to cur)
            val svc = activeService ?: return
            svc.scope.launch {
                runCatching { svc.node?.removeDraftAttachment(threadId, attId) }
            }
        }

        fun readDraftAttachment(attId: String): FfiInlineAttachment? {
            localDraftBlobs[attId]?.let { return it }
            val n = activeService?.node ?: return null
            val res = runCatching { n.readDraftAttachment(attId) }.getOrNull() ?: return null
            if (!res.found) return null
            return FfiInlineAttachment(res.mimeType, res.filename, res.data)
        }

        fun clearLocalDraft(threadId: Long) {
            draftAttachmentsFlow.value[threadId].orEmpty().forEach { localDraftBlobs.remove(it.id) }
            draftsFlow.value = draftsFlow.value + (threadId to "")
            draftAttachmentsFlow.value = draftAttachmentsFlow.value + (threadId to emptyList())
            val svc = activeService ?: return
            svc.scope.launch {
                runCatching { svc.node?.clearDraft(threadId) }
            }
        }

        fun loadAllDrafts(threadIds: List<Long>) {
            val svc = activeService ?: return
            val n = svc.node ?: return
            svc.scope.launch {
                loadDraftsForThreads(n, threadIds)
            }
        }

        private fun loadAllDraftsInternal(n: SkrivNode) {
            runCatching {
                val ids = SkrivApp.instance.repo.loadThreads().map { it.id }
                loadDraftsForThreads(n, ids)
            }
        }

        private fun loadDraftsForThreads(n: SkrivNode, threadIds: List<Long>) {
            val textUpdates = LinkedHashMap<Long, String>()
            val attUpdates = LinkedHashMap<Long, List<UiDraftAttachment>>()
            val curText = draftsFlow.value
            val curAtts = draftAttachmentsFlow.value
            for (tid in threadIds) {
                val state = runCatching { n.getDraftState(tid) }.getOrNull() ?: continue
                if (state.text.isNotEmpty() && curText[tid].isNullOrEmpty()) {
                    textUpdates[tid] = state.text
                }
                val uiAtts = state.attachments.map {
                    UiDraftAttachment(it.id, it.mimeType, it.filename, it.sizeBytes)
                }
                if (uiAtts.isNotEmpty() && curAtts[tid].isNullOrEmpty()) {
                    attUpdates[tid] = uiAtts
                }
            }
            if (textUpdates.isNotEmpty()) {
                draftsFlow.value = draftsFlow.value + textUpdates
            }
            if (attUpdates.isNotEmpty()) {
                draftAttachmentsFlow.value = draftAttachmentsFlow.value + attUpdates
            }
        }

        fun loadDraftIntoFlow(threadId: Long) {
            val svc = activeService ?: return
            svc.scope.launch {
                runCatching {
                    val state = svc.node?.getDraftState(threadId) ?: return@runCatching
                    if (state.text.isNotEmpty() && draftsFlow.value[threadId].isNullOrEmpty()) {
                        draftsFlow.value = draftsFlow.value + (threadId to state.text)
                    }
                    val uiAtts = state.attachments.map {
                        UiDraftAttachment(it.id, it.mimeType, it.filename, it.sizeBytes)
                    }
                    if (uiAtts.isNotEmpty() || draftAttachmentsFlow.value[threadId] == null) {
                        draftAttachmentsFlow.value = draftAttachmentsFlow.value + (threadId to uiAtts)
                    }
                }
            }
        }

        private val localDraftBlobs = java.util.concurrent.ConcurrentHashMap<String, FfiInlineAttachment>()

        fun notifyTelephonyChanged() {
            uiRefreshTick.value += 1
            activeService?.scheduleSnapshotPush()
        }

        fun notifyStatusChanged(msgId: String, clientMsgId: String?, status: Int, error: String?) {
            val svc = activeService ?: return
            svc.scope.launch {
                runCatching {
                    svc.node?.publishMessageStatus(msgId, clientMsgId, status, error)
                }
            }
            uiRefreshTick.value += 1
        }

        fun notifyThreadFlags(threadId: Long, flags: FfiThreadFlags) {
            val svc = activeService ?: return
            svc.scope.launch {
                runCatching { svc.node?.publishThreadFlags(threadId, flags) }
            }
        }

        fun notifyThreadRead(threadId: Long, readUpToMs: Long) {
            val svc = activeService ?: return
            svc.scope.launch {
                runCatching { svc.node?.publishThreadRead(threadId, readUpToMs) }
            }
        }

        fun notifyMessageDeleted(msgId: String, threadId: Long) {
            val svc = activeService ?: return
            svc.scope.launch {
                runCatching { svc.node?.publishMessageDeleted(msgId, threadId) }
            }
        }

        fun notifyThreadDeleted(threadId: Long) {
            val svc = activeService ?: return
            svc.scope.launch {
                runCatching { svc.node?.publishThreadDeleted(threadId) }
            }
        }
    }
}
