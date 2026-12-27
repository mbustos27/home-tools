# buy-check browser extension

While you shop, a small panel in the corner of a product page says whether the
product works with the gear you own, and what else you'd need to buy.

## Install (Opera GX; Chrome and Edge work the same way)

1. Start buy-check on your PC: `buy-personal ui` (it has to be running while you shop).
2. Open `opera://extensions` (`chrome://extensions` in Chrome).
3. Turn on **Developer mode** (top right).
4. Click **Load unpacked** and choose this folder: `C:\Users\you\Dev\buy-check\extension`.
5. Open any Amazon product page. The panel says "allow this extension". Click
   **Open the window**, then **Allow** in the buy-check window, then **I allowed it**.

## What it reads, and what it doesn't

It runs only on product pages:
- Amazon `/dp/` and `/gp/product/` pages
- eBay item pages
- Newegg, Best Buy, B&H, Walmart and Micro Center product pages

It never runs on cart, checkout, order or account pages.

It reads the product's title, price, spec table, bullet points, "what's in the
box", variations, seller, condition, and the delivery date and shipping price.

It never reads your name, address, cart, orders or account, and never clicks
anything. Amazon's delivery box can also hold your name and address, so from
that box it keeps only a date pattern and a shipping price.

It sends what it read to buy-check on your own PC (127.0.0.1) and nowhere
else. buy-check only accepts it after you allow the extension in its window.

## Personal or business

The switch at the top of the panel picks which buy-check it talks to:
Personal on port 8772, Business on port 8773. Start the business window with
`buy-business ui`.
