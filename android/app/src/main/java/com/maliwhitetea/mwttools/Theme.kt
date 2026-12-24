package com.maliwhitetea.mwttools

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.ui.graphics.Color

/** The same colors as the desktop app (src/theme/theme.css). */
private val dark = darkColorScheme(
    primary = Color(0xFF6C8CFF), onPrimary = Color(0xFF0B0D12),
    secondaryContainer = Color(0xFF2A3350), onSecondaryContainer = Color(0xFFE8EAEF),
    background = Color(0xFF0F1115), onBackground = Color(0xFFE8EAEF),
    surface = Color(0xFF0F1115), onSurface = Color(0xFFE8EAEF), onSurfaceVariant = Color(0xFF9AA1AE),
    surfaceContainer = Color(0xFF171A21), surfaceContainerHigh = Color(0xFF1F232C), surfaceContainerHighest = Color(0xFF1F232C),
    outline = Color(0xFF3A4150), outlineVariant = Color(0xFF2A2F3A), error = Color(0xFFFF6B6B),
)
private val light = lightColorScheme(
    primary = Color(0xFF3D63F0), onPrimary = Color.White,
    secondaryContainer = Color(0xFFDDE4FF), onSecondaryContainer = Color(0xFF1A1D24),
    background = Color(0xFFF4F5F8), onBackground = Color(0xFF1A1D24),
    surface = Color(0xFFF4F5F8), onSurface = Color(0xFF1A1D24), onSurfaceVariant = Color(0xFF5F6675),
    surfaceContainer = Color.White, surfaceContainerHigh = Color(0xFFEEF0F4), surfaceContainerHighest = Color(0xFFEEF0F4),
    outline = Color(0xFFB9C0CC), outlineVariant = Color(0xFFDDE1E8), error = Color(0xFFD93B3B),
)

@Composable
fun isDark(): Boolean = when (Settings.current.collectAsState().value.theme) {
    Theme.SYSTEM -> isSystemInDarkTheme()
    Theme.LIGHT -> false
    Theme.DARK -> true
}

@Composable
fun AppTheme(content: @Composable () -> Unit) =
    MaterialTheme(colorScheme = if (isDark()) dark else light, content = content)
