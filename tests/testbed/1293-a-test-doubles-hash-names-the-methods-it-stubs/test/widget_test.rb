class WidgetTest < Minitest::Test
  def test_price
    widget = Widget.new
    widget.stubs(price: 1, tax: 2)
  end
end
