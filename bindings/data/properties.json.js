// the shorthand properties configuration (src/data/properties.json), read from rust

import { rt } from "../core.js";

const config = rt.call("propertiesConfig");

export const { longhands, map, overrides, properties, property, resets, zero } = config;
export default config;
