package com.kovelyx.app.core.ui

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** Lets a platform drop costly full-window decoration (zoom, blur) on machines that can't afford it. */
internal object FullWindowEffects {
    var simplified by mutableStateOf(false)
}
