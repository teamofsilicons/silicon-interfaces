// Vercel runs this for every page and serves the files in public/ itself. It replaces
// X-Forwarded-For with the visitor's address, so that header is as good here as from a proxy on this computer.
import {handle} from '../server.mjs';

export default (req,res) => handle(req,res,undefined,'127.0.0.1');
