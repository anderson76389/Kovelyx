package com.kovelyx.app.features.home

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class FrenchGenericCatalogNameTest {
    @Test fun translatesGenericNamesWithoutChangingCustomTitles() {
        assertEquals("Nouveaux films", frenchGenericCatalogName("New Movies", "movie"))
        assertEquals("Nouvelles séries", frenchGenericCatalogName("New Series", "series"))
        assertEquals("Films populaires", frenchGenericCatalogName("Popular Movies", "movie"))
        assertEquals("Séries populaires", frenchGenericCatalogName("Popular", "series"))
        assertNull(frenchGenericCatalogName("Netflix", "movie"))
        assertNull(frenchGenericCatalogName("New Amsterdam", "series"))
    }
}
