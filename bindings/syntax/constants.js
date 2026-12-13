// the color constants of src/syntax/constants.ts, read from rust

import { rt } from "../core.js";

const constants = rt.call("colorConstants");

export const epsilon = constants.epsilon;
export const colorPrecision = constants.colorPrecision;
export const hdrColorPrecision = constants.hdrColorPrecision;
/**
 * the hdr color types (css-color-hdr-1)
 */
export const hdrColorTypes = new Set(constants.hdrColorTypes);
/**
 * the color type the hdr colors are converted to when their conversion is enabled
 */
export const hdrConversionColorType = constants.hdrConversionColorType;
