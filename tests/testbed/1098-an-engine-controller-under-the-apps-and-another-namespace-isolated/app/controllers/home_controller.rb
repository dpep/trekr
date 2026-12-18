class ApplicationController < ActionController::Base
end
class HomeController < ApplicationController
  def index
    blog_engine.posts_path
    shop.items_path
  end
end
