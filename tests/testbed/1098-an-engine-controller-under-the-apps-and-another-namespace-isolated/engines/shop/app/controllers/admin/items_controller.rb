module Admin
  class ItemsController < ActionController::Base
    def index
      home_path
      items_path
    end
  end
end
