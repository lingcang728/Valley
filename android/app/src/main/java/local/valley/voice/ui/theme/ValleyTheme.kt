package local.valley.voice.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

private val ValleyLightColors = lightColorScheme(
    primary = Color(0xFF1E7E57),
    onPrimary = Color.White,
    background = Color(0xFFF3F6F4),
    onBackground = Color(0xFF161D19),
    surface = Color(0xFFFFFFFF),
    onSurface = Color(0xFF161D19),
    onSurfaceVariant = Color(0xFF56635C),
)

private val ValleyDarkColors = darkColorScheme(
    primary = Color(0xFF39A978),
    onPrimary = Color(0xFF0A140F),
    background = Color(0xFF0F1412),
    onBackground = Color(0xFFEAF0EC),
    surface = Color(0xFF171E1B),
    onSurface = Color(0xFFEAF0EC),
    onSurfaceVariant = Color(0xFF93A199),
)

@Composable
fun ValleyTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    MaterialTheme(
        colorScheme = if (darkTheme) ValleyDarkColors else ValleyLightColors,
        content = content,
    )
}
