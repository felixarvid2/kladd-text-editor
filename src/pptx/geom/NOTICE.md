# presetShapeDefinitions.xml

`presetShapeDefinitions.xml` i den här mappen kommer från Apache POI
(`poi/src/main/resources/org/apache/poi/sl/draw/geom/presetShapeDefinitions.xml`, trunk november 2026)
och är licensierad under Apache License 2.0, se `LICENSE-APACHE-POI.txt`. Apache POI:s NOTICE:

    Apache POI
    Copyright 2003-2026 The Apache Software Foundation

    This product includes software developed at
    The Apache Software Foundation (https://www.apache.org/).

Filen bygger i sin tur på definitionerna av förinställda former i ECMA-376 del 1
(`OfficeOpenXML-DrawingMLGeometries.zip`), Copyright Ecma International.

## Ändringar i Kladd (Apache-2.0 §4b)

- `pie`: textrektangeln har `t="it" r="ir"` i stället för POI:s `t="ir" r="it"` (felet finns i ECMA-filen;
  LibreOffice har samma rättelse).
- Tomma rader och inledande blanksteg är borttagna (filen bäddas in i programmet). Inget annat är ändrat.

Utvärderaren i `mod.rs` är skriven för Kladd efter POI:s `sl/draw/geom` (formeloperatorerna, de inbyggda
variablerna och `arcTo`-vinklarna).

# presetTextWarpDefinitions.xml

`presetTextWarpDefinitions.xml` (WordArt-förvrängningarna, `warp.rs`) är oförändrad från
`OfficeOpenXML-DrawingMLGeometries.zip` i ECMA-376 del 1, femte utgåvan (december 2016), SHA-256
`89640bd4aeedfa2c578d1d1acc50d569865ebdef315fd4b468087c25e36acada`. Apache POI har ingen motsvarande fil. Filen
används enligt Ecmas upphovsrättsnotis (punkt iv: användning av specifikationen i produkter som följer
standarden):

    COPYRIGHT NOTICE
    © 2016 Ecma International
    This document may be copied, published and distributed to others, and certain derivative works of
    it may be prepared, copied, published, and distributed, in whole or in part, provided that the above
    copyright notice and this copyright license and disclaimer are included on all such copies and
    derivative works. The only derivative works that are permissible under this copyright license and
    disclaimer are:
    (i) works which incorporate all or portion of this document for the purpose of providing
    commentary or explanation (such as an annotated version of the document),
    (ii) works which incorporate all or portion of this document for the purpose of incorporating
    features that provide accessibility,
    (iii) translations of this document into languages other than English and into different
    formats and
    (iv) works by making use of this specification in standard conformant products by
    implementing (e.g. by copy and paste wholly or partly) the functionality therein.
    However, the content of this document itself may not be modified in any way, including by removing the
    copyright notice or references to Ecma International, except as required to translate it into languages other
    than English or into a different format.
    The official version of an Ecma International document is the English language version on the Ecma
    International website. In the event of discrepancies between a translated version and the official version, the
    official version shall govern.
    The limited permissions granted above are perpetual and will not be revoked by Ecma International or its
    successors or assigns.
    This document and the information contained herein is provided on an "AS IS" basis and ECMA
    INTERNATIONAL DISCLAIMS ALL WARRANTIES, EXPRESS OR IMPLIED, INCLUDING BUT NOT
    LIMITED TO ANY WARRANTY THAT THE USE OF THE INFORMATION HEREIN WILL NOT INFRINGE
    ANY OWNERSHIP RIGHTS OR ANY IMPLIED WARRANTIES OF MERCHANTABILITY OR FITNESS FOR
    A PARTICULAR PURPOSE.

Notisen följer med i paketen eftersom den här filen redan gör det (som `POI-NOTICE.md`).
