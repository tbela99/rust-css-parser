// Port of the public API of src/ast/arena.ts over the rust arenas.
//
// The columns (dataTypes, parents, ...) are typed arrays over the rust memory: reads and writes go to the arena
// without a copy. They are created again when the arena reallocates its columns (its generation changes) or when the
// memory moves (WASM memory growth). The other methods are rust calls.
//
// An arena exported with toTransferableArenaObject() or created with fromTransferableArenaObjects() uses javascript
// buffers as its columns, like the typescript arenas: the buffers can be transferred to another thread. Rust memory
// cannot be transferred, so the buffers are copied into the rust arena before each call and copied back after it,
// until the arena grows (or until the buffers are transferred: the arena can no longer be used).

import { classes, columnTypes, rt } from "../core.js";
import { ARENA, ARENAID, AstArenaNode } from "./arena-node.js";
import { EnumToken } from "./types.js";
import { NodeWalker, ValueWalker, walkerColumns } from "./walk.js";

export const TokenField = Object.freeze({
    L: 0,
    R: 1,
    Op: 2,
    Op2: 3,
    Val: 4,
    0: "L",
    1: "R",
    2: "Op",
    3: "Op2",
    4: "Val",
});

export const arenaColumns = Object.freeze([
    "dataTypes",
    "parents",
    "nextSibling",
    "previousSibling",
    "firstToken",
    "lastToken",
    "firstChild",
    "lastChild",
    "name",
    "stringValue",
    "numericValue",
    "unit",
    "flags",
    "colorType",
    "spans",
]);

/**
 * bytes of a node in the columns
 */
const NODE_SIZE = 62;

/**
 * the order of the columns in a transferable buffer (indexes of arenaColumns): the columns of 8 bytes, of 4 bytes, then
 * of 1 byte, every column is aligned. the layout of the typescript library
 */
const bufferLayout = [10, 14, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 0, 13];

/**
 * the columns of `capacity` nodes in one buffer, in the order of arenaColumns
 * @param buffer
 * @param capacity
 */
function columnViews(buffer, capacity) {
    const views = new Array(arenaColumns.length);
    let offset = 0;

    for (const index of bufferLayout) {
        const Type = columnTypes[index];

        views[index] = new Type(buffer, offset, capacity);
        offset += capacity * Type.BYTES_PER_ELEMENT;
    }

    return views;
}

export const numericTokenTypes = new Set([
    EnumToken.NumberTokenType,
    EnumToken.DimensionTokenType,
    EnumToken.LengthTokenType,
    EnumToken.AngleTokenType,
    EnumToken.TimeTokenType,
    EnumToken.FrequencyTokenType,
    EnumToken.ResolutionTokenType,
    EnumToken.PercentageTokenType,
    EnumToken.FlexTokenType,
    EnumToken.UserDefinedDimensionTokenType,
]);

export const structuredTokenTypes = new Set([
    EnumToken.BinaryExpressionTokenType,
    EnumToken.MatchExpressionTokenType,
    EnumToken.MediaQueryConditionTokenType,
    EnumToken.MediaQueryUnaryFeatureTokenType,
    EnumToken.SupportsQueryConditionTokenType,
    EnumToken.SupportsQueryUnaryConditionTokenType,
    EnumToken.WhenElseQueryConditionTokenType,
    EnumToken.WhenElseUnaryConditionTokenType,
    EnumToken.IfConditionTokenType,
    EnumToken.IfElseConditionTokenType,
    EnumToken.ContainerStyleRangeTokenType,
    EnumToken.MediaRangeQueryTokenType,
    EnumToken.ComposesSelectorNodeType,
    EnumToken.NameSpaceAttributeTokenType,
]);

const structuredFieldsCache = [];
const noFields = Object.freeze([]);

export function structuredFields(typ) {
    let fields = structuredFieldsCache[typ];

    if (fields != null) {
        return fields;
    }

    if (!structuredTokenTypes.has(typ)) {
        fields = noFields;
    } else {
        const single =
            typ === EnumToken.BinaryExpressionTokenType ||
            typ === EnumToken.IfElseConditionTokenType ||
            typ === EnumToken.MatchExpressionTokenType ||
            typ === EnumToken.NameSpaceAttributeTokenType;
        const singleLeft =
            single ||
            typ === EnumToken.MediaQueryConditionTokenType ||
            typ === EnumToken.MediaQueryUnaryFeatureTokenType ||
            typ === EnumToken.SupportsQueryUnaryConditionTokenType ||
            typ === EnumToken.WhenElseUnaryConditionTokenType;
        const singleRight = single || typ === EnumToken.ComposesSelectorNodeType;

        fields = [
            ["l", TokenField.L, singleLeft],
            ["r", TokenField.R, singleRight],
            [typ === EnumToken.MediaRangeQueryTokenType ? "op1" : "op", TokenField.Op, typ !== EnumToken.ContainerStyleRangeTokenType],
            ["op2", TokenField.Op2, true],
            ["val", TokenField.Val, false],
        ];
    }

    structuredFieldsCache[typ] = fields;
    return fields;
}

// ---- arena registry ------------------------------------------------------------------------------------------------

/**
 * state of an arena wrapper: rust handle, cached column views, javascript columns (transfer)
 */
const STATE = Symbol("state");
const states = {
    // a property of the wrapper: the columns are read for every node, a WeakMap is slower
    get: (arena) => arena?.[STATE],
    has: (arena) => arena?.[STATE] !== undefined,
    set(arena, st) {
        Object.defineProperty(arena, STATE, { value: st, writable: true, configurable: true, enumerable: false });
    },
    delete(arena) {
        arena[STATE] = undefined;
    },
};
// the wrappers by handle are `runtime.arenas`: an arena returned twice by rust is the same object. the rust arena is
// released when its wrapper is garbage collected
const registry = new FinalizationRegistry(({ runtime, handle }) => {
    runtime.arenas.delete(handle);

    try {
        runtime.call("freeArena", handle);
    } catch {}
});

let creating = null;

function register(arena, handle, runtime) {
    states.set(arena, { handle, runtime, views: new Array(arenaColumns.length).fill(null), gen: null, genValue: -1, exported: null, walkable: false });
    runtime.arenas.set(handle, new WeakRef(arena));
    registry.register(arena, { runtime, handle }, arena);
}

/**
 * the views of the columns are created again when they are read. `walkable` is true when the views read by the walkers
 * exist
 */
function resetViews(st) {
    st.views.fill(null);
    st.walkable = false;
}

/**
 * the arenas released by {@link Arena#dispose}
 */
const disposed = new WeakSet();

/**
 * release the rust arena now instead of when the wrapper is collected: its memory is recycled by the next arena. the
 * wrapper, its nodes and its views can no longer be used
 */
function dispose(arena) {
    const st = states.get(arena);

    if (st === undefined) {
        return;
    }

    states.delete(arena);
    disposed.add(arena);
    registry.unregister(arena);
    st.runtime.arenas.delete(st.handle);
    resetViews(st);
    st.gen = null;
    st.runtime.call("freeArena", st.handle);
}

function wrapArena(handle, runtime) {
    const existing = runtime.arenas.get(handle)?.deref();

    if (existing !== undefined) {
        return existing;
    }

    if (creating !== null) {
        const arena = creating;

        creating = null;
        register(arena, handle, runtime);
        return arena;
    }

    const arena = Object.create(AstArena.prototype);

    register(arena, handle, runtime);
    return arena;
}

function state(arena) {
    const st = states.get(arena);

    if (st === undefined) {
        throw new TypeError(disposed.has(arena) ? "the arena was disposed" : "not an arena");
    }

    return st;
}

function handleOf(arena, runtime) {
    const st = state(arena);

    if (runtime !== undefined && st.runtime !== runtime) {
        throw new TypeError(`the arena belongs to the ${st.runtime.name} backend, it cannot be used by the ${runtime.name} backend`);
    }

    return st.handle;
}

/**
 * a column view
 */
function column(arena, index) {
    const st = state(arena);

    if (st.exported !== null) {
        return st.exported[index];
    }

    const gen = st.gen;

    // the length of the counter is 0 when the memory moved (the memory of the WASM module has grown): the views too
    if (gen === null || gen.length === 0 || gen[0] !== st.genValue) {
        resetViews(st);
        st.genValue = currentGeneration(st);
    }

    return (st.views[index] ??= st.runtime.backend.column(st.handle, index));
}

function isTransferred(st) {
    return st.exported !== null && st.exported[0].buffer.byteLength === 0;
}

function currentGeneration(st) {
    if (st.gen === null || st.gen.length === 0) {
        st.gen = st.runtime.backend.generation(st.handle);
        st.genValue = -1;
    }

    return st.gen[0];
}

function isExported(arena) {
    return states.get(arena)?.exported != null;
}

/**
 * copy the javascript columns into the rust arenas
 */
function beforeCall(arenas) {
    for (const arena of arenas) {
        const st = state(arena);

        if (isTransferred(st)) {
            // the buffers were moved to another thread: the rust arena is no longer used
            continue;
        }

        st.runtime.call("a.writeColumns", arena, st.exported.map((view) => new Uint8Array(view.buffer, view.byteOffset, view.byteLength)));
        st.syncGen = currentGeneration(st);
    }
}

/**
 * copy the rust columns back into the javascript columns. the arena uses the rust memory again when it grew
 */
function afterCall(arenas) {
    for (const arena of arenas) {
        const st = state(arena);

        if (isTransferred(st)) {
            continue;
        }

        if (currentGeneration(st) !== st.syncGen) {
            st.exported = null;
            resetViews(st);
            st.genValue = -1;
            continue;
        }

        for (let i = 0; i < arenaColumns.length; i++) {
            const view = st.runtime.backend.column(st.handle, i);

            if (view.length !== st.exported[i].length) {
                st.exported = null;
                resetViews(st);
                st.genValue = -1;
                break;
            }

            st.exported[i].set(view);
        }
    }
}

Object.assign(classes, {
    AstArenaNode,
    /**
     * the state of an arena, when its nodes can be read by the direct calls
     */
    directState: (arena) => {
        const st = state(arena);
        return st.exported === null || st.runtime.depth > 0 ? st : null;
    },
    runtimeOf: (value) => states.get(value instanceof AstArenaNode ? value[ARENA] : value)?.runtime,
    wrapArena,
    handleOf,
    isArena: (value) => states.has(value) || disposed.has(value),
    isExported,
    beforeCall,
    afterCall,
});

// ---- walkers -------------------------------------------------------------------------------------------------------

/**
 * the function that returns the current columns of an arena to a walker: the views are created again when the arena
 * grows or when the memory moves
 */
function walkerViews(arena) {
    const st = state(arena);

    return (st.walkerViews ??= () => {
        if (st.exported !== null) {
            return st.exported;
        }

        // the length of the counter is 0 when the memory of the WASM module has grown
        if (!st.walkable || st.gen === null || st.gen.length === 0 || st.gen[0] !== st.genValue) {
            for (const index of walkerColumns) {
                column(arena, index);
            }

            st.walkable = true;
        }

        return st.views;
    });
}

// ---- arenas --------------------------------------------------------------------------------------------------------

const epochs = new Map();

/**
 * replace the node ids of the error descriptions after the nodes are renumbered, see compact()
 * @param mapping old id to new id
 * @param errors
 */
function remapErrors(mapping, errors) {
    for (const error of errors ?? []) {
        if (typeof error.node === "number") {
            error.node = mapping[error.node] || null;
        }
    }

    return mapping;
}

function call(arena, method, ...args) {
    return state(arena).runtime.call("a." + method, arena, ...args);
}

/**
 * define a method implemented by rust. it is a direct call when the arguments are at most two numbers (node ids, string
 * ids), unless the columns of the arena are synchronized around the call (an exported arena)
 */
function rustMethod(target, method) {
    target[method] = function (a, b, ...args) {
        const length = arguments.length;

        if (length > 0 && length < 3 && typeof a === "number" && (length === 1 || typeof b === "number")) {
            const st = state(this);

            if (st.exported === null || st.runtime.depth > 0) {
                return st.runtime.direct(method, st.handle, a, length === 1 ? NaN : b);
            }
        }

        return length === 0 ? call(this, method) : length === 1 ? call(this, method, a) : call(this, method, a, b, ...args);
    };
}

export class Arena {
    constructor(size = 4096) {
        creating = this;

        try {
            rt.call("newArena", size);
        } finally {
            creating = null;
        }

    }

    get root() {
        return 1;
    }

    get current() {
        return call(this, "current");
    }

    /**
     * release the memory of the arena now, see {@link dispose}
     */
    dispose() {
        dispose(this);
    }

    get transferred() {
        const st = state(this);
        return isTransferred(st) || (st.exported === null && call(this, "transferred"));
    }

    get stringTable() {
        const arena = this;

        return {
            get cache() {
                return call(arena, "stringCache");
            },
            get count() {
                return call(arena, "getStringCount");
            },
        };
    }

    get stringEpoch() {
        const epoch = call(this, "stringEpoch");
        let object = epochs.get(epoch);

        if (object === undefined) {
            object = {};
            epochs.set(epoch, object);
        }

        return object;
    }

    get errors() {
        return new Map(call(this, "errors"));
    }

    static toTransferableArenaObject(arena) {
        const st = state(arena);
        const properties = call(arena, "exportProperties", arena instanceof AstArena);
        // the columns are copied into one buffer: one transferable, see columnViews()
        const capacity = column(arena, 0).length;
        const buffer = new ArrayBuffer(capacity * NODE_SIZE);
        const views = columnViews(buffer, capacity);

        for (let i = 0; i < views.length; i++) {
            views[i].set(column(arena, i));
        }

        st.exported = views;
        st.syncGen = currentGeneration(st);

        return [properties, [buffer]];
    }

    static fromTransferableArenaObjects(properties, transferables) {
        let views;

        if (transferables.length === 1) {
            // the buffer of toTransferableArenaObject()
            views = columnViews(transferables[0], transferables[0].byteLength / NODE_SIZE);
        } else if (transferables.length === arenaColumns.length) {
            // one buffer per column, in the order of arenaColumns: copied into one buffer
            const capacity = transferables[0].byteLength;

            views = columnViews(new ArrayBuffer(capacity * NODE_SIZE), capacity);

            for (let i = 0; i < views.length; i++) {
                views[i].set(new columnTypes[i](transferables[i]));
            }
        } else {
            throw new TypeError(`expected 1 or ${arenaColumns.length} column buffers, got ${transferables.length}`);
        }

        creating = Object.create(this.prototype);

        let arena;

        try {
            arena = rt.call("arenaFromTransferables", properties, views.map((view) => new Uint8Array(view.buffer, view.byteOffset, view.byteLength)));
        } finally {
            creating = null;
        }

        const st = state(arena);

        st.exported = views;
        st.syncGen = currentGeneration(st);
        return arena;
    }

    // -- columns

    getType(id) {
        return this.dataTypes[id];
    }

    typeOf(id) {
        return id == null ? null : this.dataTypes[id];
    }

    setType(id, type) {
        this.dataTypes[id] = type;
    }

    setName(id, nameId) {
        this.name[id] = nameId;
    }

    setValue(id, valueId) {
        this.stringValue[id] = valueId;
    }

    setNumericValue(id, numericValue) {
        this.numericValue[id] = numericValue;
    }

    setUnit(id, unit) {
        this.unit[id] = unit;
    }

    getNumericValue(id) {
        return this.numericValue[id];
    }

    setParent(id, parentId) {
        this.parents[id] = parentId;
    }

    getParent(id) {
        return this.parents[id];
    }

    getFirstChild(id) {
        return this.firstChild[id];
    }

    getLastChild(id) {
        return this.lastChild[id];
    }

    getNextSibling(id) {
        return this.nextSibling[id];
    }

    getPreviousSibling(id) {
        return this.previousSibling[id];
    }

    getFirstToken(id) {
        return this.firstToken[id];
    }

    getLastToken(id) {
        return this.lastToken[id];
    }

    setColorType(id, colorType) {
        this.colorType[id] = colorType;
    }

    getColorType(id) {
        return this.colorType[id];
    }

    setFlags(id, flags) {
        this.flags[id] = flags;
    }

    getFlags(id) {
        return this.flags[id];
    }

    hasFlags(id, flag) {
        return (this.flags[id] & flag) === flag;
    }

    getCapacity() {
        return this.dataTypes.length;
    }

    getLastId() {
        return this.current;
    }

    // -- strings

    internRange(codes, start, end, source) {
        if (typeof codes === "string") {
            return call(this, "internRange", codes, start, end, source, false);
        }

        return call(this, "internRange", new Uint8Array(codes.buffer, codes.byteOffset, codes.byteLength), start, end, source, codes.BYTES_PER_ELEMENT === 2);
    }

    setSourceText(source, text, codes = null) {
        if (codes == null) {
            return call(this, "setSourceText", source, text);
        }

        return call(this, "setSourceText", source, text, new Uint8Array(codes.buffer, codes.byteOffset, codes.byteLength), codes.BYTES_PER_ELEMENT === 2);
    }

    copyStringAscii(id, target, offset) {
        const bytes = call(this, "copyStringAscii", id);

        if (typeof bytes === "number") {
            return bytes;
        }

        target.set(bytes, offset);
        return bytes.length;
    }

    appendString(builder, id) {
        return builder.appendString(call(this, "stringText", id));
    }

    internBuilder(builder) {
        return this.internString(builder.toString());
    }

    // -- walkers

    walk(node, filter, reverse) {
        return new NodeWalker(this, walkerViews(this), node, filter, reverse);
    }

    walkValues(tokens, filter, reverse) {
        return new ValueWalker(this, walkerViews(this), tokens, filter, reverse);
    }

    compact(errors) {
        return remapErrors(Uint32Array.from(call(this, "compact")), errors);
    }

    trim(errors) {
        return remapErrors(Uint32Array.from(call(this, "trim")), errors);
    }
}

for (let i = 0; i < arenaColumns.length; i++) {
    Object.defineProperty(Arena.prototype, arenaColumns[i], {
        configurable: true,
        get() {
            return column(this, i);
        },
    });
}

// the methods implemented by rust
for (const method of [
    "allocate",
    "recycle",
    "internString",
    "stringId",
    "stringLength",
    "stringCodeAt",
    "stringIndexOf",
    "stringEquals",
    "stringEqualsIgnoreCase",
    "stringStartsWith",
    "lowerStringId",
    "normalizeNameId",
    "atRuleNameId",
    "stringFlag",
    "releaseSourceCodes",
    "getName",
    "getValue",
    "getUnit",
    "getStringCount",
    "setFirstChild",
    "setLastChild",
    "setNextSibling",
    "setPreviousSibling",
    "setFirstToken",
    "getChildAt",
    "getTokenAt",
    "setChildAt",
    "fieldList",
    "hasField",
    "field",
    "fieldTokens",
    "setField",
    "appendField",
    "setLeft",
    "getLeft",
    "setRight",
    "getRight",
    "setOp",
    "getOp",
    "setOp2",
    "getOp2",
    "setSpan",
    "copySpan",
    "getSourceId",
    "getSpanStart",
    "getSpanEnd",
    "setSpandStart",
    "setSpanEnd",
    "resolveString",
    "detach",
    "getValueParent",
    "getValueOwner",
    "find",
    "findAll",
    "findLast",
    "findByValue",
    "findValue",
    "subTokens",
    "findChild",
    "findToken",
    "siblings",
    "children",
    "tokens",
    "tokenCount",
    "setChildren",
    "setChildList",
    "setTokens",
    "setTokenList",
    "moveChildren",
    "appendChildren",
    "appendChildList",
    "appendTokens",
    "appendTokenList",
    "appendChild",
    "appendToken",
    "prependTokens",
    "equalsIgnoreCase",
    "startsWith",
    "resize",
    "compactStrings",
    "mark",
    "isMarked",
    "release",
    "getErrors",
    "setErrors",
    "childCount",
]) {
    rustMethod(Arena.prototype, method);
}

if (typeof Symbol.dispose === "symbol") {
    // `using arena = new AstArena()`
    Arena.prototype[Symbol.dispose] = Arena.prototype.dispose;
}

export class AstArena extends Arena {
    /**
     * the parser of appendText() and appendFile(): registered by parse(), parseSync(), transform() and
     * transformSync() with the options of the stylesheet
     * @internal
     */
    appender = null;

    get inputLengths() {
        return call(this, "inputLengths");
    }

    /**
     * parse css with the options of the stylesheet of the arena, and append its nodes to the stylesheet: it acts as
     * calling parse() with the css. the options cannot be changed
     * @param input the css: a string, an ArrayBuffer or a view of an ArrayBuffer (utf-8), or a stream
     * @returns the stylesheet (`ast`) with the errors and the stats of the css
     */
    appendText(input) {
        return this.appender == null
            ? Promise.reject(new Error("appendText(): the arena was not created by the parser"))
            : this.appender.text(input);
    }

    /**
     * load a file with the loader of the stylesheet, parse it with the options of the stylesheet and append its nodes
     * to the stylesheet: it acts as calling parse() with the file
     * @param file the path or the url of the file
     * @returns the stylesheet (`ast`) with the errors and the stats of the file
     */
    appendFile(file) {
        return this.appender == null
            ? Promise.reject(new Error("appendFile(): the arena was not created by the parser"))
            : this.appender.file(file);
    }

    toObject(id) {
        return new AstArenaNode(this, id);
    }

    import(source, id, deep = true) {
        return call(this, "import", source, id, deep);
    }
}

for (const method of [
    "getState",
    "setState",
    "isInvalid",
    "sourceIndex",
    "setLocation",
    "setTokenLocation",
    "copyLocation",
    "spanLocation",
    "hasLocation",
    "getLocation",
    "getSource",
    "createStyleSheet",
    "createRule",
    "createAtRule",
    "createDeclaration",
    "createComment",
    "createToken",
    "createColor",
    "createFunction",
    "createList",
    "createBinaryExpression",
    "createFraction",
    "hasFraction",
    "getFraction",
    "setFraction",
    "numerator",
    "denominator",
    "str",
    "setStr",
    "setUnitString",
    "isNumeric",
    "replaceToken",
    "take",
    "copyToken",
    "resetToken",
    "fromObject",
    "toPlainObject",
    "tokenToObject",
    "cloneNode",
    "clone",
    "indexOf",
    "insertBefore",
    "insertAfter",
    "prependChildren",
    "replaceChild",
    "hasChildren",
    "getSelector",
    "setSelector",
    "setNameString",
    "setValueString",
    "expand",
    "replaceCompound",
]) {
    rustMethod(AstArena.prototype, method);
}

export { ARENA, ARENAID };
