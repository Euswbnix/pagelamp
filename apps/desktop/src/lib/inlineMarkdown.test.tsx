import { render } from "@testing-library/react";
import { expect, it } from "vitest";
import { inlineMarkdown } from "./inlineMarkdown";

function html(text: string) {
  return render(<p>{inlineMarkdown(text)}</p>).container.innerHTML;
}

it("renders bold, italic and code, and nothing else", () => {
  expect(html("A **key** idea, *in short*, is `f(x)`.")).toBe(
    "<p>A <strong>key</strong> idea, <em>in short</em>, is <code>f(x)</code>.</p>",
  );
  // Markup from a model stays text; links and images are not rendered.
  expect(html('<img src=x onerror="alert(1)"> [a](https://x.test)')).toBe(
    '<p>&lt;img src=x onerror="alert(1)"&gt; [a](https://x.test)</p>',
  );
  expect(html("2 * 3 * 4")).toBe("<p>2 * 3 * 4</p>");
});

it.each([
  "With 200 people, 0.5*200 = 100 fall below and 0.25*200 = 50 above.",
  "x**2 + y**2",
  "2*w*h and (a*b) + (c*d)",
  "0.5*(a+b)*c",
  "2*π*r + x²*y + 10%*z",
  "3*-2 and 2*√n*k",
])("keeps the signs of a formula: %s", (formula) => {
  expect(html(formula)).toBe(`<p>${formula}</p>`);
});

it("still renders what stands beside a formula or between Chinese characters", () => {
  expect(html("这是*重点*，**2*3** 写成 `0.5*200`，x**2 的**平方**。")).toBe(
    "<p>这是<em>重点</em>，<strong>2*3</strong> 写成 <code>0.5*200</code>，x**2 的<strong>平方</strong>。</p>",
  );
  expect(html("So 2*3 = 6, *the product*, and **x** is 6.")).toBe(
    "<p>So 2*3 = 6, <em>the product</em>, and <strong>x</strong> is 6.</p>",
  );
  expect(html("**Root**s and *leaf*s, **stem**s.")).toBe(
    "<p><strong>Root</strong>s and <em>leaf</em>s, <strong>stem</strong>s.</p>",
  );
});
