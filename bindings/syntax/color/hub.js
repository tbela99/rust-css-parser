// the conversion of the color spaces through xyz-d65 (src/syntax/color/hub.ts)

import { rt } from "../../core.js";

/**
 * true if the channels of a color type are converted by convertValues()
 */
export function isConvertibleColorType(type) {
    return rt.call("isConvertibleColorType", type);
}

/**
 * convert the channels of a color from a color space to another, null if one of them is not converted
 */
export function convertValues(from, to, values) {
    return rt.call("convertValues", from, to, values);
}
