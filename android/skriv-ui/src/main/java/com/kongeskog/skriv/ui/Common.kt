package com.kongeskog.skriv.ui

import android.graphics.Bitmap
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.IndicationNodeFactory
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.InteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathBuilder
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.node.DelegatableNode
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.qrcode.QRCodeWriter
import com.mudita.mmd.components.buttons.ButtonMMD
import com.mudita.mmd.components.buttons.OutlinedButtonMMD
import com.mudita.mmd.components.divider.HorizontalDividerMMD
import com.mudita.mmd.components.switcher.SwitchMMD
import com.mudita.mmd.components.text.TextMMD
import com.mudita.mmd.components.text_field.TextFieldDefaultsMMD
import com.mudita.mmd.components.text_field.TextFieldMMD

/*
 * Exact Still / Mudita Messages E Ink design language:
 * pure #FFFFFF canvas, #000000 ink, 64dp header + MMD divider, 1.8dp open line icons,
 * 72dp list rows over dotted dividers, zero ripple/animations/elevation.
 */

/** Disables Material ripple animations globally so taps snap cleanly on e-ink in a single frame. */
object NoIndication : IndicationNodeFactory {
    override fun create(interactionSource: InteractionSource): DelegatableNode = object : Modifier.Node() {}
    override fun hashCode(): Int = -1
    override fun equals(other: Any?): Boolean = other === this
}

private fun lineIcon(name: String, draw: PathBuilder.() -> Unit): ImageVector =
    ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f)
        .path(
            stroke = SolidColor(Color.Black),
            strokeLineWidth = 1.8f,
            strokeLineCap = StrokeCap.Round,
            strokeLineJoin = StrokeJoin.Round,
            pathBuilder = draw,
        )
        .build()

private fun PathBuilder.circle(cx: Float, cy: Float, r: Float) {
    moveTo(cx - r, cy)
    arcToRelative(r, r, 0f, true, true, 2 * r, 0f)
    arcToRelative(r, r, 0f, true, true, -2 * r, 0f)
    close()
}

object SkrivIcons {
    val Back = lineIcon("Back") {
        moveTo(20f, 12f); lineTo(4f, 12f)
        moveTo(11f, 5f); lineTo(4f, 12f); lineTo(11f, 19f)
    }
    val More = lineIcon("More") {
        listOf(5f, 12f, 19f).forEach { circle(it, 12f, 2f) }
    }
    val Send = lineIcon("Send") {
        moveTo(3f, 4f); lineTo(21f, 12f); lineTo(3f, 20f); lineTo(6f, 12f); close()
        moveTo(6f, 12f); lineTo(13f, 12f)
    }
    val Plus = lineIcon("New") {
        moveTo(12f, 5f); lineTo(12f, 19f)
        moveTo(5f, 12f); lineTo(19f, 12f)
    }
    val ChatPlus = lineIcon("New message") {
        moveTo(12f, 5.5f)
        lineTo(5.5f, 5.5f)
        arcToRelative(2f, 2f, 0f, false, false, -2f, 2f)
        lineTo(3.5f, 20.5f)
        lineTo(8f, 17.5f)
        lineTo(17.5f, 17.5f)
        arcToRelative(2f, 2f, 0f, false, false, 2f, -2f)
        lineTo(19.5f, 12f)
        moveTo(17f, 3f); lineTo(17f, 10f)
        moveTo(13.5f, 6.5f); lineTo(20.5f, 6.5f)
    }
    val Search = lineIcon("Search") {
        circle(10.5f, 10.5f, 6f)
        moveTo(15f, 15f); lineTo(20.5f, 20.5f)
    }
    val Close = lineIcon("Close") {
        moveTo(6f, 6f); lineTo(18f, 18f)
        moveTo(18f, 6f); lineTo(6f, 18f)
    }
    val Chevron = lineIcon("Open") {
        moveTo(9f, 5f); lineTo(16f, 12f); lineTo(9f, 19f)
    }
    val Check = lineIcon("Selected") {
        moveTo(5f, 12f); lineTo(10f, 17f); lineTo(19f, 7f)
    }
    val Settings = lineIcon("Settings") {
        listOf(6f to 15f, 12f to 7f, 18f to 13f).forEach { (y, knob) ->
            moveTo(3f, y); lineTo(knob - 2f, y)
            moveTo(knob + 2f, y); lineTo(21f, y)
            circle(knob, y, 2f)
        }
    }
    // Matches Mudita Messages' & Still's composer photo icon: rounded square, sun, rolling hills.
    val Attach = lineIcon("Photo") {
        moveTo(4.75f, 2.75f)
        lineTo(19.25f, 2.75f)
        arcToRelative(2f, 2f, 0f, false, true, 2f, 2f)
        lineTo(21.25f, 19.25f)
        arcToRelative(2f, 2f, 0f, false, true, -2f, 2f)
        lineTo(4.75f, 21.25f)
        arcToRelative(2f, 2f, 0f, false, true, -2f, -2f)
        lineTo(2.75f, 4.75f)
        arcToRelative(2f, 2f, 0f, false, true, 2f, -2f)
        close()
        circle(14.75f, 8.75f, 2.75f)
        moveTo(15f, 21f)
        curveTo(14.566f, 18.714f, 13.324f, 16.655f, 11.497f, 15.19f)
        curveTo(9.669f, 13.725f, 7.375f, 12.95f, 5.022f, 13.002f)
        curveTo(4.344f, 13.001f, 3.667f, 13.063f, 3f, 13.189f)
        moveTo(21f, 16.641f)
        curveTo(19.999f, 16.216f, 18.949f, 15.999f, 17.892f, 16f)
        curveTo(16.554f, 15.996f, 15.229f, 16.337f, 14f, 17f)
    }
    val File = lineIcon("File") {
        moveTo(6f, 3f); lineTo(14f, 3f); lineTo(18f, 7f); lineTo(18f, 21f); lineTo(6f, 21f); close()
        moveTo(14f, 3f); lineTo(14f, 7f); lineTo(18f, 7f)
    }
    val Download = lineIcon("Save") {
        moveTo(12f, 4f); lineTo(12f, 15f)
        moveTo(7f, 10f); lineTo(12f, 15f); lineTo(17f, 10f)
        moveTo(5f, 19f); lineTo(19f, 19f)
    }
    val Bell = lineIcon("Notifications") {
        moveTo(10.27f, 21f)
        arcToRelative(2f, 2f, 0f, false, false, 3.46f, 0f)
        moveTo(3.26f, 15.33f)
        arcToRelative(1f, 1f, 0f, false, false, 0.74f, 1.67f)
        horizontalLineTo(20f)
        arcToRelative(1f, 1f, 0f, false, false, 0.74f, -1.67f)
        curveTo(19.41f, 13.96f, 18f, 12.5f, 18f, 8f)
        arcToRelative(6f, 6f, 0f, false, false, -12f, 0f)
        curveTo(6f, 12.5f, 4.59f, 13.96f, 3.26f, 15.33f)
        close()
    }
    val Pin = lineIcon("Pin") {
        moveTo(12f, 17f); verticalLineTo(22f)
        moveTo(9f, 10.76f)
        arcToRelative(2f, 2f, 0f, false, true, -1.11f, 1.79f)
        lineToRelative(-1.78f, 0.9f)
        arcTo(2f, 2f, 0f, false, false, 5f, 15.24f)
        verticalLineTo(16f)
        arcToRelative(1f, 1f, 0f, false, false, 1f, 1f)
        horizontalLineTo(18f)
        arcToRelative(1f, 1f, 0f, false, false, 1f, -1f)
        verticalLineToRelative(-0.76f)
        arcToRelative(2f, 2f, 0f, false, false, -1.11f, -1.79f)
        lineToRelative(-1.78f, -0.9f)
        arcTo(2f, 2f, 0f, false, true, 15f, 10.76f)
        verticalLineTo(7f)
        arcToRelative(1f, 1f, 0f, false, true, 1f, -1f)
        arcToRelative(2f, 2f, 0f, false, false, 0f, -4f)
        horizontalLineTo(8f)
        arcToRelative(2f, 2f, 0f, false, false, 0f, 4f)
        arcToRelative(1f, 1f, 0f, false, true, 1f, 1f)
        close()
    }
    val Archive = lineIcon("Archive") {
        moveTo(3f, 3f); horizontalLineTo(21f)
        arcToRelative(1f, 1f, 0f, false, true, 1f, 1f)
        verticalLineTo(7f)
        arcToRelative(1f, 1f, 0f, false, true, -1f, 1f)
        horizontalLineTo(3f)
        arcToRelative(1f, 1f, 0f, false, true, -1f, -1f)
        verticalLineTo(4f)
        arcToRelative(1f, 1f, 0f, false, true, 1f, -1f)
        close()
        moveTo(4f, 8f); verticalLineTo(19f)
        arcToRelative(2f, 2f, 0f, false, false, 2f, 2f)
        horizontalLineTo(18f)
        arcToRelative(2f, 2f, 0f, false, false, 2f, -2f)
        verticalLineTo(8f)
        moveTo(10f, 12f); horizontalLineTo(14f)
    }
    val Trash = lineIcon("Delete") {
        moveTo(3f, 6f); horizontalLineTo(21f)
        moveTo(19f, 6f); verticalLineTo(20f)
        arcToRelative(2f, 2f, 0f, false, true, -2f, 2f)
        horizontalLineTo(7f)
        arcToRelative(2f, 2f, 0f, false, true, -2f, -2f)
        verticalLineTo(6f)
        moveTo(8f, 6f); verticalLineTo(4f)
        arcToRelative(2f, 2f, 0f, false, true, 2f, -2f)
        horizontalLineTo(14f)
        arcToRelative(2f, 2f, 0f, false, true, 2f, 2f)
        verticalLineTo(6f)
        moveTo(10f, 11f); verticalLineTo(17f)
        moveTo(14f, 11f); verticalLineTo(17f)
    }
    val Person = lineIcon("Participant") {
        circle(12f, 7f, 4f)
        moveTo(19f, 21f); verticalLineTo(19f)
        arcToRelative(4f, 4f, 0f, false, false, -4f, -4f)
        horizontalLineTo(9f)
        arcToRelative(4f, 4f, 0f, false, false, -4f, 4f)
        verticalLineTo(21f)
    }
    val Mail = lineIcon("Unread") {
        moveTo(4f, 4f); horizontalLineTo(20f)
        arcToRelative(2f, 2f, 0f, false, true, 2f, 2f)
        verticalLineTo(18f)
        arcToRelative(2f, 2f, 0f, false, true, -2f, 2f)
        horizontalLineTo(4f)
        arcToRelative(2f, 2f, 0f, false, true, -2f, -2f)
        verticalLineTo(6f)
        arcToRelative(2f, 2f, 0f, false, true, 2f, -2f)
        close()
        moveTo(22f, 7f); lineTo(13.03f, 12.7f)
        arcToRelative(1.94f, 1.94f, 0f, false, true, -2.06f, 0f)
        lineTo(2f, 7f)
    }
    val Mute = lineIcon("Muted") {
        moveTo(8.7f, 3.8f)
        arcToRelative(6f, 6f, 0f, false, true, 9.3f, 5f)
        lineTo(18f, 12f)
        moveTo(10.3f, 21f)
        arcToRelative(2f, 2f, 0f, false, false, 3.4f, 0f)
        moveTo(17f, 17f)
        lineTo(4f, 17f)
        arcToRelative(3f, 3f, 0f, false, false, 2f, -3f)
        lineTo(6f, 10f)
        moveTo(3f, 3f); lineTo(21f, 21f)
    }
    val Phone = lineIcon("Call") {
        moveTo(22f, 16.92f)
        verticalLineToRelative(3f)
        arcToRelative(2f, 2f, 0f, false, true, -2.18f, 2f)
        arcToRelative(19.79f, 19.79f, 0f, false, true, -8.63f, -3.07f)
        arcToRelative(19.5f, 19.5f, 0f, false, true, -6f, -6f)
        arcToRelative(19.79f, 19.79f, 0f, false, true, -3.07f, -8.67f)
        arcTo(2f, 2f, 0f, false, true, 4.11f, 2f)
        horizontalLineToRelative(3f)
        arcToRelative(2f, 2f, 0f, false, true, 2f, 1.72f)
        arcToRelative(12.84f, 12.84f, 0f, false, false, 0.7f, 2.81f)
        arcToRelative(2f, 2f, 0f, false, true, -0.45f, 2.11f)
        lineTo(8.09f, 9.91f)
        arcToRelative(16f, 16f, 0f, false, false, 6f, 6f)
        lineToRelative(1.27f, -1.27f)
        arcToRelative(2f, 2f, 0f, false, true, 2.11f, -0.45f)
        arcToRelative(12.84f, 12.84f, 0f, false, false, 2.81f, 0.7f)
        arcTo(2f, 2f, 0f, false, true, 22f, 16.92f)
        close()
    }
}

/** White full-screen column under the Still / Mudita Messages app bar. */
@Composable
fun SkrivScreen(
    title: String,
    onBack: (() -> Unit)? = null,
    /** Small line above the title, as "SMS" sits above a contact name in Messages. */
    label: String? = null,
    onTitle: (() -> Unit)? = null,
    actions: @Composable RowScope.() -> Unit = {},
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(Modifier.fillMaxSize().background(Color.White)) {
        Row(
            Modifier.fillMaxWidth().height(64.dp).padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (onBack != null) {
                BarAction(SkrivIcons.Back, stringResource(R.string.ui_back), onBack)
                Spacer(Modifier.width(4.dp))
            } else {
                Spacer(Modifier.width(12.dp))
            }
            Column(Modifier.weight(1f).then(if (onTitle != null) Modifier.clickable(onClick = onTitle) else Modifier)) {
                if (!label.isNullOrBlank()) {
                    TextMMD(label, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                TextMMD(
                    title,
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.Bold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            actions()
        }
        HorizontalDividerMMD()
        content()
    }
}

/** Exact Still SearchBarScreen: 64dp top bar hosting an auto-focused borderless search field. */
@Composable
fun SearchBarScreen(
    query: String,
    onQueryChange: (String) -> Unit,
    placeholder: String,
    onBack: () -> Unit,
    actions: @Composable RowScope.() -> Unit = {},
    content: @Composable ColumnScope.() -> Unit,
) {
    val focusRequester = remember { FocusRequester() }
    LaunchedEffect(Unit) { focusRequester.requestFocus() }
    Column(Modifier.fillMaxSize().background(Color.White)) {
        Row(
            Modifier.fillMaxWidth().height(64.dp).padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BarAction(SkrivIcons.Back, stringResource(R.string.ui_back), onBack)
            TextFieldMMD(
                value = query,
                onValueChange = onQueryChange,
                modifier = Modifier.weight(1f).focusRequester(focusRequester),
                textStyle = MaterialTheme.typography.bodyLarge,
                singleLine = true,
                placeholder = {
                    TextMMD(
                        placeholder,
                        style = MaterialTheme.typography.bodyLarge,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                },
                colors = TextFieldDefaultsMMD.colors(
                    focusedIndicatorColor = Color.White,
                    unfocusedIndicatorColor = Color.White,
                ),
            )
            if (query.isNotEmpty()) {
                BarAction(SkrivIcons.Close, stringResource(R.string.ui_clear)) { onQueryChange("") }
            }
            actions()
        }
        HorizontalDividerMMD()
        content()
    }
}

/** 48dp icon button for the app bar (30dp open line icon, matching Still). */
@Composable
fun BarAction(icon: ImageVector, label: String, onClick: () -> Unit) {
    Box(Modifier.size(48.dp).clickable(onClick = onClick), contentAlignment = Alignment.Center) {
        Icon(icon, label, Modifier.size(30.dp), tint = Color.Black)
    }
}

/** The filled rounded-square primary action on the list screen (matches Still & Mudita Messages). */
@Composable
fun BarPrimary(icon: ImageVector, label: String, onClick: () -> Unit) {
    Box(Modifier.size(52.dp).clickable(onClick = onClick), contentAlignment = Alignment.Center) {
        Box(
            Modifier.size(42.dp).background(Color.Black, RoundedCornerShape(10.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(icon, label, Modifier.size(26.dp), tint = Color.White)
        }
    }
}

/** 40dp outlined square button like Mudita Messages' & Still's Send button, in a 48dp tap target. */
@Composable
fun SquareButton(icon: ImageVector, description: String, onClick: () -> Unit) {
    Box(Modifier.size(48.dp).clickable(onClick = onClick), contentAlignment = Alignment.Center) {
        Box(
            Modifier.size(40.dp).border(2.dp, Color.Black, RoundedCornerShape(11.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(icon, description, Modifier.size(24.dp), tint = Color.Black)
        }
    }
}

/** Dotted rule between list rows in Messages/Still, inset 16dp from both edges. */
@Composable
fun DottedDivider() {
    Canvas(Modifier.fillMaxWidth().padding(horizontal = 16.dp).height(1.dp)) {
        drawLine(
            Color.Black,
            Offset(0f, size.height / 2),
            Offset(size.width, size.height / 2),
            strokeWidth = size.height,
            pathEffect = PathEffect.dashPathEffect(floatArrayOf(2f, 3f)),
        )
    }
}

/** Fixed-height 72dp list row matching Still, with optional leading icon. */
@Composable
fun ListRow(
    title: String,
    detail: String? = null,
    bold: Boolean = true,
    icon: ImageVector? = null,
    onClick: (() -> Unit)? = null,
    trailing: @Composable RowScope.() -> Unit = {},
) {
    Row(
        Modifier
            .fillMaxWidth()
            .height(72.dp)
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) {
            Icon(
                icon,
                contentDescription = null,
                modifier = Modifier.padding(end = 14.dp).size(24.dp),
                tint = Color.Black,
            )
        }
        Column(Modifier.weight(1f)) {
            TextMMD(
                title,
                style = MaterialTheme.typography.titleMedium,
                fontWeight = if (bold) FontWeight.Bold else FontWeight.Normal,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (!detail.isNullOrBlank()) {
                TextMMD(
                    detail,
                    style = MaterialTheme.typography.bodyMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        trailing()
    }
    DottedDivider()
}

@Composable
fun NavRow(title: String, detail: String? = null, onClick: () -> Unit, icon: ImageVector? = null) =
    ListRow(title, detail, icon = icon, onClick = onClick) {
        Icon(SkrivIcons.Chevron, null, Modifier.size(24.dp), tint = Color.Black)
    }

@Composable
fun SwitchRow(title: String, checked: Boolean, onChange: (Boolean) -> Unit, icon: ImageVector? = null) =
    ListRow(title, icon = icon, onClick = { onChange(!checked) }) {
        SwitchMMD(checked = checked, onCheckedChange = onChange)
    }

@Composable
fun ChoiceRow(title: String, selected: Boolean, onClick: () -> Unit) =
    ListRow(title, bold = selected, onClick = onClick) {
        if (selected) Icon(SkrivIcons.Check, stringResource(R.string.ui_selected), Modifier.size(26.dp), tint = Color.Black)
    }

@Composable
fun PrimaryButton(text: String, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) {
    ButtonMMD(onClick, modifier.height(56.dp), enabled) {
        TextMMD(text, style = MaterialTheme.typography.titleMedium, maxLines = 1, color = Color.White)
    }
}

@Composable
fun SecondaryButton(text: String, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) {
    OutlinedButtonMMD(onClick, modifier.height(56.dp), enabled) {
        TextMMD(text, style = MaterialTheme.typography.titleMedium, maxLines = 1)
    }
}

/** Crisp 1-bit monochrome QR code rendered cleanly for E Ink (nearest-neighbor, zero antialiasing). */
@Composable
fun QrCodeView(payload: String, size: Dp = 220.dp) {
    val bmp: ImageBitmap? = remember(payload) {
        runCatching {
            val hints = mapOf(EncodeHintType.MARGIN to 1)
            val matrix = QRCodeWriter().encode(payload, BarcodeFormat.QR_CODE, 256, 256, hints)
            val w = matrix.width
            val h = matrix.height
            val pixels = IntArray(w * h)
            for (y in 0 until h) {
                val off = y * w
                for (x in 0 until w) {
                    pixels[off + x] = if (matrix.get(x, y)) 0xFF000000.toInt() else 0xFFFFFFFF.toInt()
                }
            }
            Bitmap.createBitmap(pixels, w, h, Bitmap.Config.ARGB_8888).asImageBitmap()
        }.getOrNull()
    }
    Box(
        modifier = Modifier
            .size(size)
            .border(2.dp, Color.Black, RoundedCornerShape(4.dp))
            .background(Color.White)
            .padding(8.dp),
        contentAlignment = Alignment.Center,
    ) {
        if (bmp != null) {
            Image(
                bitmap = bmp,
                contentDescription = stringResource(R.string.ui_pairing_qr),
                modifier = Modifier.fillMaxSize(),
                filterQuality = FilterQuality.None,
            )
        } else {
            TextMMD(stringResource(R.string.ui_qr_error), style = MaterialTheme.typography.bodySmall)
        }
    }
}
