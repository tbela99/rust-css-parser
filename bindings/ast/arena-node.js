// Object view of an arena node (port of src/ast/arena-node.ts): the properties are read from and written to the
// rust arena when they are accessed.

import { EnumToken } from "./types.js";
import { classes, runtimeOf } from "../core.js";

export const ARENAID = Symbol.for("@tbela99/css-parser/ARENAID");
export const ARENA = Symbol.for("@tbela99/css-parser/ARENA");

export function isNodeObjectType(typ) {
    switch (typ) {
        case EnumToken.StyleSheetNodeType:
        case EnumToken.RuleNodeType:
        case EnumToken.KeyframesRuleNodeType:
        case EnumToken.AtRuleNodeType:
        case EnumToken.KeyframesAtRuleNodeType:
        case EnumToken.CommentNodeType:
        case EnumToken.CDOCOMMNodeType:
        case EnumToken.DeclarationNodeType:
        case EnumToken.CssVariableTokenType:
        case EnumToken.CssVariableImportTokenType:
        case EnumToken.CssVariableDeclarationMapTokenType:
            return true;
    }

    return false;
}

function frozen(value) {
    return Array.isArray(value) ? Object.freeze(value) : value;
}

/**
 * read a property. `method` is "nodeGet." followed by the key: the method of the direct calls
 */
function get(node, method) {
    const arena = node[ARENA];
    const st = classes.directState(arena);

    return frozen(
        st === null
            ? runtimeOf(arena).call("a.nodeGet", arena, node[ARENAID], method.slice(8))
            : st.runtime.direct(method, st.handle, node[ARENAID], NaN),
    );
}

function set(node, key, value) {
    runtimeOf(node[ARENA]).call("a.nodeSet", node[ARENA], node[ARENAID], key, value);
}

// the accessors are members of the class: they are inlined by the engine like methods, the objects only have two fields
export class AstArenaNode {
    constructor(arena, id) {
        this[ARENA] = arena;
        this[ARENAID] = id;
    }

    get typ() {
        return this[ARENA].dataTypes[this[ARENAID]];
    }

    set typ(typ) {
        this[ARENA].dataTypes[this[ARENAID]] = typ;
    }

    toJSON() {
        return this[ARENA].toPlainObject(this[ARENAID]);
    }

    [Symbol.for("nodejs.util.inspect.custom")]() {
        return this.toJSON();
    }
    get nam() {
        return get(this, "nodeGet.nam");
    }

    set nam(value) {
        set(this, "nam", value);
    }

    get sel() {
        return get(this, "nodeGet.sel");
    }

    set sel(value) {
        set(this, "sel", value);
    }

    get val() {
        return get(this, "nodeGet.val");
    }

    set val(value) {
        set(this, "val", value);
    }

    get chi() {
        return get(this, "nodeGet.chi");
    }

    set chi(value) {
        set(this, "chi", value);
    }

    get tokens() {
        return get(this, "nodeGet.tokens");
    }

    set tokens(value) {
        set(this, "tokens", value);
    }

    get unit() {
        return get(this, "nodeGet.unit");
    }

    set unit(value) {
        set(this, "unit", value);
    }

    get cal() {
        return get(this, "nodeGet.cal");
    }

    set cal(value) {
        set(this, "cal", value);
    }

    get attr() {
        return get(this, "nodeGet.attr");
    }

    set attr(value) {
        set(this, "attr", value);
    }

    get kin() {
        return get(this, "nodeGet.kin");
    }

    set kin(value) {
        set(this, "kin", value);
    }

    get sign() {
        return get(this, "nodeGet.sign");
    }

    set sign(value) {
        set(this, "sign", value);
    }

    get op() {
        return get(this, "nodeGet.op");
    }

    set op(value) {
        set(this, "op", value);
    }

    get op1() {
        return get(this, "nodeGet.op1");
    }

    set op1(value) {
        set(this, "op1", value);
    }

    get op2() {
        return get(this, "nodeGet.op2");
    }

    set op2(value) {
        set(this, "op2", value);
    }

    get l() {
        return get(this, "nodeGet.l");
    }

    set l(value) {
        set(this, "l", value);
    }

    get r() {
        return get(this, "nodeGet.r");
    }

    set r(value) {
        set(this, "r", value);
    }

    get loc() {
        const value = get(this, "nodeGet.loc");
        return value != null ? Object.freeze(value) : value;
    }

    set loc(value) {
        set(this, "loc", value);
    }

    get state() {
        return get(this, "nodeGet.state");
    }

    set state(value) {
        set(this, "state", value);
    }

    get errors() {
        return get(this, "nodeGet.errors");
    }

    set errors(value) {
        set(this, "errors", value);
    }

    get parent() {
        return get(this, "nodeGet.parent");
    }

    set parent(value) {
        set(this, "parent", value);
    }
}
