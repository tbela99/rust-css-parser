// Port of src/ast/walk.ts: the iterators of arena.walk() and arena.walkValues().
//
// The walkers read the columns of the arena, that are views of the rust memory: there is no call of rust, for the nodes
// or for the filters. The children of a node are read when the next node is requested: the node may be modified by the
// caller. The views are read again after every callback (`columns()`): the arena may have grown.

import { EnumAstNodeStatus, EnumToken, WalkerEvent, WalkerOptionEnum } from "./types.js";

// the indexes of the columns, see arenaColumns in arena.js
const DATA_TYPES = 0;
const NEXT_SIBLING = 2;
const PREVIOUS_SIBLING = 3;
const FIRST_TOKEN = 4;
const FIRST_CHILD = 6;
const LAST_CHILD = 7;
const FLAGS = 12;

/**
 * the columns read by the walkers
 */
export const walkerColumns = [DATA_TYPES, NEXT_SIBLING, PREVIOUS_SIBLING, FIRST_TOKEN, FIRST_CHILD, LAST_CHILD, FLAGS];

/**
 * push the direct value tokens of a token onto a stack: the token list, then the fields of a structured token. they are
 * pushed in order, then reversed in place (unless reverse is true) so that they are popped in order
 */
function pushValues(columns, stack, value, reverse) {
    const first = stack.length;
    const nextSibling = columns[NEXT_SIBLING];
    const firstToken = columns[FIRST_TOKEN];
    let token = firstToken[value];

    while (token !== 0) {
        stack.push(token);
        token = nextSibling[token];
    }

    if ((columns[FLAGS][value] & EnumAstNodeStatus.HasChildren) === 0) {
        let child = columns[FIRST_CHILD][value];

        while (child !== 0) {
            if (columns[DATA_TYPES][child] === EnumToken.ListTokenType) {
                token = firstToken[child];

                while (token !== 0) {
                    stack.push(token);
                    token = nextSibling[token];
                }
            } else {
                stack.push(child);
            }

            child = nextSibling[child];
        }
    }

    if (!reverse) {
        for (let i = first, j = stack.length - 1; i < j; i++, j--) {
            const swap = stack[i];

            stack[i] = stack[j];
            stack[j] = swap;
        }
    }
}

/**
 * iterator of arena.walk(): node ids (and value tokens when `attributes` is set) in document order
 */
export class NodeWalker {
    #arena;
    #columns;
    #stack;
    #filter;
    #reverse;
    #children = true;
    #attributes = false;
    // node returned by the last call of next(): its children are pushed by the next call
    #current = 0;
    // value returned by the filter for the current node
    #option = null;

    /**
     * @param arena
     * @param columns {() => TypedArray[]} the current columns of the arena
     * @param node
     * @param filter
     * @param reverse
     */
    constructor(arena, columns, node, filter, reverse) {
        this.#arena = arena;
        this.#columns = columns;
        this.#stack = [node];

        if (filter != null && typeof filter === "object") {
            this.#filter = filter.filter ?? null;
            this.#reverse = filter.reverse === true;
            this.#attributes = filter.attributes === true;
            this.#children = filter.children ?? true;
        } else {
            this.#filter = filter ?? null;
            this.#reverse = reverse === true;
        }
    }

    [Symbol.iterator]() {
        return this;
    }

    #expand(node, option) {
        if (typeof option === "number" && option & WalkerOptionEnum.IgnoreChildren) {
            return;
        }

        const columns = this.#columns();
        const stack = this.#stack;

        if (this.#attributes) {
            pushValues(columns, stack, node, this.#reverse);
        }

        if (this.#children && columns[FLAGS][node] & EnumAstNodeStatus.HasChildren) {
            // children are pushed in reverse so that they are popped in document order
            let child = columns[this.#reverse ? FIRST_CHILD : LAST_CHILD][node];
            const sibling = columns[this.#reverse ? NEXT_SIBLING : PREVIOUS_SIBLING];

            while (child !== 0) {
                stack.push(child);
                child = sibling[child];
            }
        }
    }

    next() {
        const stack = this.#stack;
        const filter = this.#filter;

        if (this.#current !== 0) {
            this.#expand(this.#current, this.#option);
            this.#current = 0;
        }

        while (stack.length > 0) {
            const node = stack.pop();
            let option = null;

            if (filter !== null) {
                option = filter(this.#arena, node);

                if (typeof option === "number") {
                    if (option & WalkerOptionEnum.Ignore) {
                        continue;
                    }

                    if (option & WalkerOptionEnum.Stop) {
                        break;
                    }

                    if (option & WalkerOptionEnum.Children) {
                        // the node is not returned, its children are walked
                        this.#expand(node, option);
                        continue;
                    }
                }
            }

            this.#current = node;
            this.#option = option;

            return { done: false, value: node };
        }

        return this.return();
    }

    /**
     * stop the iteration (break of a for ... of loop)
     */
    return(value) {
        this.#stack.length = 0;
        this.#current = 0;

        return { done: true, value };
    }

    throw(error) {
        this.return();

        throw error;
    }
}

/**
 * iterator of arena.walkValues(): token ids in document order
 */
export class ValueWalker {
    #arena;
    #columns;
    #stack = [];
    #fn = null;
    #type = null;
    #eventType = WalkerEvent.Enter;
    #reverse;
    // token returned by the last call of next(): its children are visited by the next call
    #current = 0;
    // value returned by the filter for the current token
    #option = null;

    constructor(arena, columns, tokens, filter, reverse) {
        this.#arena = arena;
        this.#columns = columns;
        this.#reverse = reverse === true;

        if (typeof tokens === "number") {
            // the value tokens of a node or a token
            pushValues(columns(), this.#stack, tokens, this.#reverse);
        } else {
            this.#push(tokens);
        }

        if (typeof filter === "function") {
            this.#fn = filter;
        } else if (filter != null) {
            this.#fn = filter.fn ?? null;
            this.#type = filter.type ?? null;
            this.#eventType = filter.event ?? WalkerEvent.Enter;
        }
    }

    [Symbol.iterator]() {
        return this;
    }

    /**
     * the filter function is called for the token
     */
    #isValid(token) {
        const type = this.#type;

        if (type === null) {
            return true;
        }

        if (typeof type === "function") {
            return type(this.#arena, token);
        }

        const tokenType = this.#columns()[DATA_TYPES][token];

        return tokenType === type || (Array.isArray(type) && type.includes(tokenType));
    }

    /**
     * add tokens to visit
     */
    #push(tokens) {
        const stack = this.#stack;

        if (this.#reverse) {
            for (let i = 0; i < tokens.length; i++) {
                stack.push(tokens[i]);
            }
        } else {
            for (let i = tokens.length - 1; i >= 0; i--) {
                stack.push(tokens[i]);
            }
        }
    }

    /**
     * children of the token returned by the previous call, then the leave event
     */
    #leave(value) {
        const option = this.#option;

        if (typeof option !== "number" || (option & WalkerOptionEnum.IgnoreChildren) === 0) {
            pushValues(this.#columns(), this.#stack, value, this.#reverse);
        }

        if (this.#eventType & WalkerEvent.Leave && this.#fn !== null && this.#isValid(value)) {
            const option = this.#fn(this.#arena, value, WalkerEvent.Leave);

            if (Array.isArray(option)) {
                this.#push(option);
            }
        }
    }

    next() {
        const stack = this.#stack;

        if (this.#current !== 0) {
            this.#leave(this.#current);
            this.#current = 0;
        }

        while (stack.length > 0) {
            const value = stack.pop();

            this.#option = null;

            if (this.#fn !== null && this.#eventType & WalkerEvent.Enter && this.#isValid(value)) {
                const option = this.#fn(this.#arena, value, WalkerEvent.Enter);

                this.#option = option;

                if (typeof option === "number") {
                    if (option & WalkerOptionEnum.Stop) {
                        break;
                    }

                    if (option & WalkerOptionEnum.Ignore) {
                        continue;
                    }
                } else if (Array.isArray(option)) {
                    this.#push(option);
                }
            }

            this.#current = value;

            return { done: false, value };
        }

        return this.return();
    }

    /**
     * stop the iteration (break of a for ... of loop)
     */
    return(value) {
        this.#stack.length = 0;
        this.#current = 0;

        return { done: true, value };
    }

    throw(error) {
        this.return();

        throw error;
    }
}
