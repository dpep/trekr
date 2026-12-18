class Order
  def initialize
    @total = 1
  end

  Line = Struct.new(:price) do
    def cost
      @total ||= price
    end

    def twice = @total * 2
  end

  def total = @total
end

module Cached
  extend ActiveSupport::Concern

  def cache = @cache = {}

  class_methods do
    def cache = @cache ||= []

    def clear = @cache.clear
  end
end
