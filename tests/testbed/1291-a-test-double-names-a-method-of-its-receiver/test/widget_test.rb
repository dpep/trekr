class WidgetTest < Minitest::Test
  def test_price
    widget = Widget.build
    widget.stubs(:price).returns(1)
    widget.expects(:tax).never
    Widget.stubs(:build).returns(widget)
    widget.stub(:price, 2) { widget.price }
    widget.stubs(:missing_thing)
  end
end
