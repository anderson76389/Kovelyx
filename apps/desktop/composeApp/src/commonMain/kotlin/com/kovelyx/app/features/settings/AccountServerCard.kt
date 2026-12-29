package com.kovelyx.app.features.settings

import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.kovelyx.app.core.ui.KovelyxSurfaceCard
import com.kovelyx.app.features.auth.ServerConnectionHost
import nuvio.composeapp.generated.resources.Res
import nuvio.composeapp.generated.resources.server_menu_change_custom
import nuvio.composeapp.generated.resources.server_menu_official
import nuvio.composeapp.generated.resources.settings_account_server
import nuvio.composeapp.generated.resources.settings_account_server_default
import nuvio.composeapp.generated.resources.settings_account_server_description
import org.jetbrains.compose.resources.stringResource

/** Choose which account server this device uses. Local data stays on the device. */
@Composable
internal fun AccountServerCard() {
    ServerConnectionHost { activeServer, onUseOfficial, onConnectCustom ->
        KovelyxSurfaceCard {
            Text(
                text = stringResource(Res.string.settings_account_server),
                style = MaterialTheme.typography.titleMedium,
                color = MaterialTheme.colorScheme.onSurface,
                fontWeight = FontWeight.SemiBold,
            )
            Spacer(modifier = Modifier.height(8.dp))
            Text(
                text = if (activeServer.isCustom) activeServer.backendUrl
                else stringResource(Res.string.settings_account_server_default),
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.primary,
            )
            Spacer(modifier = Modifier.height(8.dp))
            Text(
                text = stringResource(Res.string.settings_account_server_description),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(modifier = Modifier.height(12.dp))
            OutlinedButton(onClick = onConnectCustom, modifier = Modifier.fillMaxWidth()) {
                Text(stringResource(Res.string.server_menu_change_custom))
            }
            if (activeServer.isCustom) {
                Spacer(modifier = Modifier.height(8.dp))
                OutlinedButton(onClick = onUseOfficial, modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(Res.string.server_menu_official))
                }
            }
        }
    }
}
